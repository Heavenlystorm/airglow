#!/usr/bin/env python3
"""Collect the sources that correspond to the packaged Linux binaries.

For maintainers only. Run after build.py in the same disposable Ubuntu builder
with deb-src indexes. The desktop packages do not use this script or apt.
"""

import os
import re
import runpy
import tarfile
import tempfile
from email.parser import Parser
from pathlib import Path

# The catalog CI also loads this module under python -I without a script path.
guides = runpy.run_path(str(Path(__file__).with_name("guides.py")))


def ubuntu_files(manifest, cache):
    from build import output, run, sha

    packages = sorted(set(re.findall(r"^.* Ubuntu source (\S+) (\S+)$", manifest, re.M)))
    if not packages:
        raise ValueError("Missing source package versions")
    cache.mkdir(parents=True, exist_ok=True)
    records = output("apt-cache", "--only-source", "showsrc", *(name for name, _ in packages))
    metadata = {}
    parser = Parser()
    for block in records.split("\n\n"):
        entry = parser.parsestr(block)
        metadata[(entry["Package"], entry["Version"])] = entry["Checksums-Sha256"]
    files = {}
    for pair in packages:
        checksums = metadata.get(pair)
        if not checksums:
            raise ValueError(f"No signed source index entry for {pair}. Refresh deb-src on the builder.")
        for row in checksums.strip().splitlines():
            digest, size, name = row.split()
            if Path(name).name != name or not re.fullmatch(r"[a-f0-9]{64}", digest):
                raise ValueError("Malformed source record")
            files[cache / name] = (digest, int(size))
    if not all(path.is_file() for path in files):
        run("apt-get", "-o", "Acquire::Retries=3", "--only-source", "--download-only",
            "source", *(f"{name}={version}" for name, version in packages), cwd=cache)
    for path, (digest, size) in files.items():
        if path.is_symlink() or path.stat().st_size != size or sha(path) != digest:
            raise ValueError(f"Source mismatch for {path.name}")
    print(f"Verified {len(files)} source files from {len(packages)} Ubuntu source packages.")
    return sorted(files)


def add_app_sources(tar, prefix, root):
    # Include the static catalogs consumed by include_str! and both build.rs
    # scripts. Never glob private hardware reports into the published archive.
    for item in ["installer/linux", "crates", ".cargo/config.toml", "Cargo.toml",
                 "Cargo.lock", "LICENSE", "licenses", "airglow.ico", "README.md",
                 "THIRD_PARTY_NOTICES.md", "installer/public-guides.txt",
                 *(f"docs/{p.name}" for p in guides["public_guides"](root)),
                 "hardware/build/native.rs", "hardware/build/components.rs", "hardware/build/validate.rs",
                 "hardware/build/bridge_usb.rs", "hardware/keychron.json", "hardware/logitech.json",
                 "hardware/native.json", "hardware/profiles.json",
                 "hardware/components.json", "hardware/evidence.json",
                 "hardware/pilot/scenarios.json", "hardware/pilot/runs.json",
                 "tools/hardware/fixture.json"]:
        path = root / item
        if not path.exists():
            raise ValueError(f"Missing application source {item}")
        for file in sorted(path.rglob("*")) if path.is_dir() else [path]:
            if file.is_file() and "__pycache__" not in file.parts:
                if file.is_symlink() or not file.resolve().is_relative_to(root):
                    raise ValueError(f"Refusing unexpected source link {file}")
                tar.add(file, f"{prefix}/app/{file.relative_to(root).as_posix()}")


def verify_package_guides(root, deb_tree, rpm, output):
    # Query the 64-bit extension tag. RPM also supplies it for older 32-bit
    # headers, while newer builds can omit FILESIZES completely.
    # https://rpm.org/docs/latest/manual/large_files.html
    listing = output("rpm", "-qp", "--qf", "[%{FILENAMES}\t%{LONGFILESIZES}\n]", rpm)
    guides["verify_guides"](root, deb_tree, listing)


def main():
    from build import HERE, OUT, ROOT, UPSTREAM, VENDOR, VERSION, output, run, sha

    if os.geteuid() == 0:
        raise SystemExit("Run as the unprivileged user that built the packages.")
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
        work = Path(tmp)
        deb = OUT / f"Airglow-Setup-{VERSION}-linux-x86_64.deb"
        run("dpkg-deb", "--extract", deb, work / "installed")
        rpm = OUT / f"Airglow-Setup-{VERSION}-linux-x86_64.rpm"
        verify_package_guides(ROOT, work / "installed", rpm, output)
        doc = work / "installed/usr/share/licenses/airglow"
        manifest = (doc / "sources.txt").read_text()
        libraries = ubuntu_files(manifest, VENDOR / "ubuntu-sources")
        upstream = []
        for directory, (project, rev) in UPSTREAM.items():
            repo = VENDOR / directory
            if rev not in manifest or output("git", "-C", repo, "rev-parse", "HEAD").strip() != rev:
                raise ValueError(f"Source revision mismatch for {project}")
            run("git", "-C", repo, "diff", "--quiet", "HEAD", "--")
            archive = work / f"{project}-{rev}.tar"
            run("git", "-C", repo, "archive", f"--prefix={project}/", f"--output={archive}", rev)
            upstream.append(archive)
        changed = VENDOR / "openrgb-build-src"
        run("python3", HERE / "prepare-bridge.py", VENDOR, UPSTREAM["openrgb-src"][1])
        patch = work / "OpenRGB-hybrid-controllers.patch"
        patch.write_text(output("git", "-C", changed, "diff", "HEAD", "--"))
        if patch.stat().st_size == 0:
            raise ValueError("Missing hybrid controller patch")
        result = work / f"Airglow-{VERSION}-linux-sources.tar.gz"
        prefix = f"Airglow-{VERSION}-linux-sources"
        with tarfile.open(result, mode="w:gz", compresslevel=2) as tar:
            for path in libraries:
                tar.add(path, f"{prefix}/ubuntu/{path.name}")
            for path in [*upstream, patch, doc / "sources.txt", doc / "THIRD_PARTY_NOTICES.md"]:
                tar.add(path, f"{prefix}/{path.name}")
            add_app_sources(tar, prefix, ROOT)
        checks = OUT / "SHA256SUMS"
        lines = [line for line in checks.read_text().splitlines() if not line.endswith(result.name)]
        lines.append(f"{sha(result)}  {result.name}")
        result.replace(OUT / result.name)
        checks.write_text("\n".join(lines) + "\n")
        print(lines[-1])


if __name__ == "__main__":
    main()
