#!/usr/bin/env python3
"""Offline checks for same-commit release recovery."""

import hashlib
import io
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import Mock
import zipfile


tools = runpy.run_path(str(Path(__file__).with_name("restore_linux.py")))
verify = tools["verified_archive"]


class RestoreLinux(unittest.TestCase):
    def setUp(self):
        self.repo = "owner/airglow"
        self.sha = "a" * 40
        self.run = dict(id=45, repository=dict(full_name=self.repo, id=1),
                        head_repository=dict(full_name=self.repo), head_sha=self.sha,
                        head_branch="main", event="push", path=".github/workflows/linux.yml",
                        status="completed", conclusion="success")
        self.item = dict(id=48, name="linux-packages", digest="sha256:" + "1" * 64, expired=False,
                         size_in_bytes=10, workflow_run=dict(id=45, head_sha=self.sha,
                                                           repository_id=1, head_repository_id=1))

    def check(self, run, *items):
        api = Mock(side_effect=[run, dict(artifacts=items)])
        return verify(api, self.repo, self.sha, "45")

    def test_selects_only_the_verified_main_build(self):
        self.assertEqual(self.check(self.run, dict(name="linux-desktop-checks"), self.item), self.item)
        for key, value in dict(id=46, event="pull_request", head_repository=dict(full_name="a/fork"),
                               head_sha="b" * 40, path=".github/workflows/unrelated.yml",
                               head_branch="dev", status="in_progress", conclusion="failure").items():
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.check(dict(self.run, **{key: value}), self.item)
        with self.assertRaises(ValueError):
            verify(None, self.repo, self.sha, "1/../2")

    def test_wrong_or_missing_artifact(self):
        source = self.item["workflow_run"]
        for items in [(), (self.item, self.item), (dict(self.item, expired=True),),
                      (dict(self.item, workflow_run=dict(source, head_repository_id=2)),),
                      (dict(self.item, workflow_run=dict(source, head_sha="b" * 40)),),
                      (dict(self.item, workflow_run=dict(source, id=98)),),
                      (dict(self.item, digest=None),), (dict(self.item, name="other"),)]:
            with self.subTest(items=items), self.assertRaises(ValueError):
                self.check(self.run, *items)

    def test_bytes_and_archive_contents_before_extraction(self):
        f = io.BytesIO()
        with zipfile.ZipFile(f, "w") as archive:
            archive.writestr("a.deb", b"sample")
        correct = dict(size_in_bytes=f.tell(), digest="sha256:" + hashlib.sha256(f.getvalue()).hexdigest())
        with tempfile.TemporaryDirectory() as work:
            dest = Path(work) / "packages"
            for item, name in [(dict(correct, digest=self.item["digest"]), "a.deb"),
                               (dict(correct, size_in_bytes=2), "a.deb"), (correct, "a.rpm")]:
                with self.subTest(name=name), self.assertRaises(ValueError):
                    f.seek(0, 2)
                    tools["unpack"](f, item, [name], dest)
                self.assertFalse(dest.exists())
            f.seek(0, 2)
            tools["unpack"](f, correct, ["a.deb"], dest)
            self.assertEqual((dest / "a.deb").read_bytes(), b"sample")


if __name__ == "__main__":
    unittest.main()
