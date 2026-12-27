#!/usr/bin/env python3
"""Materialize two external source trees for an isolated Qt build. Runs no upstream code."""

import argparse
import json
from pathlib import Path
import tarfile

from ownership import AFTER, DETECT, digest, policy, release_pins, split
from source import DIGESTS, STABLE, TRIAL, check, load, scan, verify


def extract(data, rev, dest):
    archive = data / f"openrgb-{rev[:7]}.tar.gz"
    verify(archive, DIGESTS[rev])
    target = dest / ("stable" if rev == STABLE else "candidate")
    target.mkdir()
    with tarfile.open(archive, "r:gz") as source:
        members = []
        for member in source:
            root, _, relative = member.name.partition("/")
            check((member.isfile() or member.isdir()) and root == f"OpenRGB-{rev}",
                  "Unexpected archive member")
            if relative:
                # Short source roots also fit Windows' legacy MAX_PATH limit.
                members.append(member.replace(name=relative))
        source.extractall(path=target, members=members, filter="data")
    return target


def stage(data, out):
    release_pins()
    check(not out.is_relative_to(Path(__file__).resolve().parents[2]),
          "Keep upstream source trees outside the Airglow repository")
    stable = {entry.key for entry in scan(load(data, STABLE))}
    candidate = load(data, TRIAL)
    rows = scan(candidate)
    additions = {entry.key for entry in rows} - stable
    modified = split(candidate, rows)
    settings = policy(modified, additions)
    out.mkdir(parents=True, exist_ok=False)
    first = extract(data, STABLE, out)
    second = extract(data, TRIAL, out)
    (second / DETECT).write_bytes(candidate[DETECT].encode("utf-8"))
    check(digest((second / DETECT).read_bytes().decode("utf-8")) == AFTER, "Unexpected staged detector")
    # Keep the fixture apart from either build. It is not a complete managed profile.
    (out / "detector-fixture.json").write_text(json.dumps(settings, indent=2) + "\n", encoding="utf-8")
    print(f"Staged {first.name} and {second.name}. No binary was run or installed.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True, help="New directory outside the repository")
    args = parser.parse_args()
    stage(args.data.resolve(), args.out.resolve())
