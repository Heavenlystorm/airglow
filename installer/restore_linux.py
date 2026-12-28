#!/usr/bin/env python3
"""Read an immutable Linux desktop artifact for a manual same-commit release."""

import hashlib
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import tempfile
import zipfile


def require(condition, message):
    if not condition:
        raise ValueError(message)


def verified_archive(api, project, commit, run_id):
    require(re.fullmatch(r"[1-9][0-9]{0,18}", run_id), "Expected a numeric Linux run ID")
    require(re.fullmatch(r"[0-9a-f]{40}", commit), "Expected a full source commit")
    run = api(f"actions/runs/{run_id}")
    require(run["id"] == int(run_id) and run["head_sha"] == commit and
            run["repository"]["full_name"] == run["head_repository"]["full_name"] == project and
            run["path"] == ".github/workflows/linux.yml" and run["event"] == "push" and
            run["head_branch"] == "main" and run["status"] == "completed" and
            run["conclusion"] == "success", "Expected successful Linux desktop CI at the release commit")
    artifacts = api(f"actions/runs/{run_id}/artifacts")
    selected = [a for a in artifacts["artifacts"] if a["name"] == "linux-packages"]
    require(len(selected) == 1, "Expected exactly one Linux package artifact")
    item = selected[0]
    source = item["workflow_run"]
    require(not item["expired"] and source["id"] == run["id"] and source["head_sha"] == commit and
            source["repository_id"] == source["head_repository_id"] == run["repository"]["id"] and
            isinstance(item["id"], int) and item["id"] > 0 and
            0 < item["size_in_bytes"] < 1024**3 and
            re.fullmatch(r"sha256:[0-9a-f]{64}", item["digest"] or ""),
            "Invalid source, expiration, size or digest on Linux package artifact")
    return item


def unpack(stream, item, names, destination):
    require(stream.tell() == item["size_in_bytes"], "Unexpected download length")
    stream.seek(0)
    require("sha256:" + hashlib.file_digest(stream, "sha256").hexdigest() == item["digest"],
            "Linux archive failed GitHub digest verification")
    stream.seek(0)
    with zipfile.ZipFile(stream) as archive:
        require(sorted(archive.namelist()) == sorted(names) and all(Path(n).name == n for n in names)
                and sum(info.file_size for info in archive.infolist()) < 1024**3,
                "Unexpected Linux package set")
        destination.mkdir(parents=True, exist_ok=False)
        for name in names:
            with archive.open(name) as src, (destination / name).open("xb") as dst:
                shutil.copyfileobj(src, dst)


def main():
    release = runpy.run_path("installer/release.py")
    project = release["REPO"]
    commit = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    require(os.environ["GITHUB_EVENT_NAME"] == "workflow_dispatch" and
            os.environ["GITHUB_REPOSITORY"] == project and os.environ["RELEASE_SHA"] == commit,
            "Recovery requires manual release dispatch and the matching tagged checkout")
    run = os.environ["LINUX_RUN"]
    item = verified_archive(release["api"], project, commit, run)
    print(f"Restoring {project} Linux run {run} at {commit}, artifact {item['id']} {item['digest']}")
    dest = Path("dist/linux")
    with tempfile.TemporaryFile() as stream:
        subprocess.run(["gh", "api", f"repos/{project}/actions/artifacts/{item['id']}/zip"],
                       check=True, stdout=stream, timeout=360)
        unpack(stream, item, release["files_for"]("linux"), dest)
    release["check_packages"]("linux", dest)


if __name__ == "__main__":
    main()
