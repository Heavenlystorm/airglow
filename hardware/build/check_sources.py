#!/usr/bin/env python3
"""Exercise the Linux source whitelist without installing anything or fetching packages."""

from pathlib import Path
import posixpath
import re
import runpy
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[2]
# Compile-time paths with a literal source. Generated OUT_DIR files are rebuilt.
LITERAL = re.compile(r'(?:include(?:_str|_bytes)?!\(\s*|#\[path\s*=\s*)"([^"]+)"')


def main():
    add_sources = runpy.run_path(str(ROOT / "installer/linux/source-bundle.py"))["add_app_sources"]
    with tempfile.TemporaryFile() as staging:
        with tarfile.open(fileobj=staging, mode="w") as archive:
            add_sources(archive, "check", ROOT)
        staging.seek(0)
        with tarfile.open(fileobj=staging, mode="r") as archive:
            members = set(archive.getnames())
            if len(members) != len(archive.getmembers()):
                raise ValueError("Duplicate application source")
            guide_file = "installer/public-guides.txt"
            for required in (guide_file, "installer/linux/guides.py"):
                if f"check/app/{required}" not in members:
                    raise ValueError(f"Missing package source {required}")
            guides = set((ROOT / guide_file).read_text(encoding="ascii").splitlines())
            required_guides = {"FULL_INSTALL.md", "LINUX.md", "LIGHTING_CHANNELS.md",
                               "HARDWARE_TESTS.md", "COMPONENT_SOURCES.md"}
            public = {f"check/app/docs/{name}" for name in guides}
            actual = {name for name in members if name.startswith("check/app/docs/")}
            if not required_guides <= guides or actual != public:
                raise ValueError("Expected only the listed public guides in the source archive")
            for name in sorted(public):
                text = archive.extractfile(name).read().decode("utf-8")
                for target in re.findall(r"\]\((?!https?://|#)([^)#]+)", text):
                    if target not in guides:
                        raise ValueError(f"{name} links to missing packaged guide {target}")
            count = 0
            for name in sorted(members):
                local = name.removeprefix("check/app/")
                if local == guide_file or local.startswith(("hardware/", "tools/hardware/", "docs/")):
                    if archive.extractfile(name).read() != (ROOT / local).read_bytes():
                        raise ValueError(f"Different packaged source {local}")
                if name.endswith(".rs"):
                    for path in LITERAL.findall(archive.extractfile(name).read().decode("utf-8")):
                        target = posixpath.normpath(posixpath.join(posixpath.dirname(name), path))
                        if target not in members:
                            raise ValueError(f"{local} references missing source {target}")
                        count += 1
            print(f"Checked {len(members)} application sources and {count} Rust include paths.")


if __name__ == "__main__":
    main()
