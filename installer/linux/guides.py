"""Public documentation shared by the desktop packages and source archive."""

import re
from pathlib import Path, PurePosixPath


def public_guides(root: Path) -> list[Path]:
    docs = root / "docs"
    manifest = root / "installer/public-guides.txt"
    if docs.is_symlink() or manifest.is_symlink():
        raise ValueError("Redirected documentation path")
    names = manifest.read_text(encoding="ascii").splitlines()
    if not names or len(set(names)) != len(names):
        raise ValueError("Missing or duplicate public guide")
    guides = []
    for name in names:
        if not re.fullmatch(r"[A-Z][A-Z0-9_]*\.md", name):
            raise ValueError("Invalid public guide name")
        source = docs / name
        if not source.is_file() or source.is_symlink():
            raise ValueError(f"Expected a regular public guide at docs/{name}")
        details = source.stat()
        if details.st_nlink != 1 or not details.st_size:
            raise ValueError(f"Expected a regular public guide at docs/{name}")
        guides.append(source)
    return guides


def verify_guides(root: Path, deb_tree: Path, rpm_listing: str):
    """Check package contents before any distribution can exclude optional docs."""
    directory = PurePosixPath("/usr/share/doc/airglow")
    installed = deb_tree / directory.relative_to("/")
    expected = {p.name: p.read_bytes() for p in public_guides(root)}
    expected["copyright"] = (root / "LICENSE").read_bytes()
    if {p.name for p in installed.iterdir()} != expected.keys():
        raise ValueError("Unexpected Debian guide set")
    for name, data in expected.items():
        path = installed / name
        if path.is_symlink() or path.read_bytes() != data:
            raise ValueError(f"Incorrect Debian guide {name}")
    rpm = {}
    for entry in rpm_listing.splitlines():
        path, size = entry.rsplit("\t", 1)
        if path.startswith(f"{directory}/"):
            name = path.removeprefix(f"{directory}/")
            if name in rpm:
                raise ValueError(f"Duplicate RPM guide {name}")
            rpm[name] = int(size)
    if rpm != {name: len(data) for name, data in expected.items()}:
        raise ValueError("Missing, unexpected or incorrectly sized RPM documentation")
    print(f"Verified {len(expected) - 1} public guides in both package formats")
