"""Rehydrate the two pinned Git checkouts from the public 4.0.0 source bundle."""

import hashlib
import io
from pathlib import Path, PurePosixPath
import subprocess
import sys
import tarfile


# Project, tag, build directory, SHA-256 of git archive and original commit object.
PINS = {
    "8e16de27858cf2be6af54a33ce003df74cb9fd3e": (
        "OpenRGB", "release_1.1", "openrgb-src",
        "03b59a6dc9b0b7e66bb8392322b5c4952b6f4e46821559f262ee4edca3a5bd17",
        b'tree a5c3f7581615f912226cfc57078b150a36bfb102\nparent 2544151f15fdadb3a538670236b920b603c6cdfc\nauthor Adam Honse <calcprogrammer1@gmail.com> 1792186639 -0500\ncommitter Adam Honse <calcprogrammer1@gmail.com> 1792186639 -0500\n\nOpenRGB version 1.1\n',
    ),
    "238df449ecc0a56a70a3c8f4ebf46bb46857af27": (
        "hidapi-hotplug", "hidapi-hotplug-0.15.0", "hidapi-src",
        "a9f22777ebb206b636d5d6580e8a8fcc33cce1624cefb45c8cc8c61a7b7b91aa",
        b'tree 44ff6707418bdca3ae3aa452ea1f62d108fe5a7e\nparent 921fd57fbbeee66b9f428d66a42a94116e973cc9\nauthor Adam Honse <calcprogrammer1@gmail.com> 1768807164 -0600\ncommitter Adam Honse <calcprogrammer1@gmail.com> 1786074963 -0500\n\nAdd packaging and CI files\n',
    ),
}


def restore(data, revision):
    project, tag, name, digest, commit = PINS[revision]
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"Unexpected archive for {project}")
    root = Path("target/linux-vendor") / name
    root.mkdir(parents=True)
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:") as archive:
        if archive.pax_headers.get("comment") != revision:
            raise ValueError(f"Unexpected revision for {project}")
        for member in archive:
            parts = PurePosixPath(member.name).parts
            if not parts or parts[0] != project or ".." in parts or ".git" in parts:
                raise ValueError(member.name)
            if member.isdir():
                continue
            if not member.isfile():
                raise ValueError(member.name)
            path = root.joinpath(*parts[1:])
            path.parent.mkdir(parents=True, exist_ok=True)
            with path.open("xb") as file:
                file.write(archive.extractfile(member).read())
            path.chmod(0o755 if member.mode & 0o111 else 0o644)

    def git(*args, data=None):
        return subprocess.check_output(["git", "-C", root, *args], input=data).strip()

    git("init", "-q")
    git("add", "-f", "-A")
    tree = git("write-tree")
    if commit.splitlines()[0] != b"tree " + tree:
        raise ValueError(f"Unexpected tree for {project}: {tree!r}")
    if git("hash-object", "-t", "commit", "-w", "--stdin", data=commit).decode() != revision:
        raise ValueError(f"Unexpected commit for {project}")
    (root / ".git/shallow").write_text(revision + "\n")
    git("update-ref", "HEAD", revision)
    git("tag", tag, revision)
    git("fsck", "--full")
    if git("status", "--porcelain"):
        raise ValueError(f"Dirty checkout for {project}")
    print(f"Verified {project} {revision}")


def main(bundle):
    digest = hashlib.sha256()
    with open(bundle, "rb") as file:
        for chunk in iter(lambda: file.read(1024 * 1024), b""):
            digest.update(chunk)
    if digest.hexdigest() != "369555a47a17147aa17c23459001ba3632504b9eef93598968a343c35e79de52":
        raise ValueError("Unexpected 4.0.0 Linux source archive")
    wanted = {f"Airglow-4.0.0-linux-sources/{pin[0]}-{rev}.tar": rev for rev, pin in PINS.items()}
    with tarfile.open(bundle, "r|gz") as archive:
        for member in archive:
            if member.name in wanted and member.isfile():
                restore(archive.extractfile(member).read(), wanted.pop(member.name))
                if not wanted:
                    return
    raise ValueError(f"Missing sources: {list(wanted)}")


if __name__ == "__main__":
    main(sys.argv[1])
