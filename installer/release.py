#!/usr/bin/env python3
"""Publish paired Airglow releases or an explicitly scoped Windows beta."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]
REPO = "Heavenlystorm/airglow"
WORKSPACE = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]
VERSION = WORKSPACE["package"]["version"]
WINDOWS_ONLY_BETA = WORKSPACE.get("metadata", {}).get("release", {}).get("windows-only-beta")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def api(path, method="GET", **data):
    command = ["gh", "api", f"repos/{REPO}/{path}", "--method", method]
    if data:
        command += ["--input", "-"]
    payload = json.dumps(data).encode() if data else None
    return json.loads(subprocess.check_output(command, input=payload))


def tag_for(platform):
    return ("linux-v" if platform == "linux" else "v") + VERSION


def release_platforms():
    # A missing Linux tag or package must never silently turn a paired release
    # into a Windows-only one. Scope the exception to one exact beta version.
    if WINDOWS_ONLY_BETA == VERSION:
        require(re.fullmatch(r"\d+\.\d+\.\d+-beta\.\d+", VERSION),
                "Only a numbered beta may ship for Windows alone")
        return ("windows",)
    return ("linux", "windows")


def notes(platform):
    return (ROOT / "docs" / f"RELEASE_NOTES_{tag_for(platform)}.md").read_text(encoding="utf-8")


def resolve():
    require(os.environ["GITHUB_REPOSITORY"] == REPO, "Unexpected release repository")
    require(os.environ["RELEASE_TAG"] == tag_for("windows"), "Tag must match Cargo.toml")
    require(re.fullmatch(r"\d+\.\d+\.\d+(?:-[0-9A-Za-z]+(?:\.[0-9A-Za-z]+)*)?", VERSION),
            "Unsupported release version")
    sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    for platform in release_platforms():
        tag = tag_for(platform)
        require(api(f"commits/{tag}")["sha"] == sha, f"{tag} does not match the build commit")
        require(notes(platform).strip(), f"Missing release notes for {platform}")
    return sha


def files_for(platform):
    if platform == "windows":
        return ["Airglow.exe", f"Airglow-Setup-{VERSION}-windows-x64.exe",
                "Airglow-Setup-windows-x64.exe", "Airglow-Helper-windows-x64.zip",
                f"Airglow-{VERSION}-windows-x64-portable.zip", "SHA256SUMS.txt"]
    return [f"Airglow-Setup-{VERSION}-linux-x86_64.deb",
            f"Airglow-Setup-{VERSION}-linux-x86_64.rpm",
            f"Airglow-{VERSION}-linux-sources.tar.gz", "SHA256SUMS"]


def check_format(path):
    with path.open("rb") as stream:
        if path.suffix == ".exe":
            header = stream.read(64)
            require(header.startswith(b"MZ"), f"Invalid executable: {path}")
            stream.seek(int.from_bytes(header[60:64], "little"))
            pe = stream.read(26)
            # Inno Setup's bootstrap can be 32-bit. Only the app is self-updated.
            require(pe.startswith(b"PE\0\0"), f"Expected a PE image: {path}")
            if path.name == "Airglow.exe":
                require(pe[4:6] == b"\x64\x86" and pe[24:26] == b"\x0b\x02"
                        and int.from_bytes(pe[22:24], "little") & 0x2002 == 2,
                        "The in-app updater requires a Windows x64 executable")
        else:
            magic = {".deb": b"!<arch>\ndebian-binary", ".rpm": b"\xed\xab\xee\xdb",
                     ".gz": b"\x1f\x8b", ".zip": b"PK\x03\x04"}[path.suffix]
            require(stream.read(len(magic)) == magic, f"Unexpected file format: {path}")


def check_packages(platform, directory):
    names = files_for(platform)
    require({p.name for p in directory.iterdir()} == set(names),
            f"Missing or unexpected files in {directory}")
    digests = {}
    for name in names:
        path = directory / name
        require(path.is_file() and not path.is_symlink(), f"Invalid asset: {name}")
        if name != names[-1]:
            check_format(path)
        with path.open("rb") as stream:
            digests[name] = hashlib.file_digest(stream, "sha256").hexdigest()
    lines = (directory / names[-1]).read_text(encoding="ascii").splitlines()
    expected = [f"{digests[name]}  {name}" for name in names[:-1]]
    require(sorted(lines) == sorted(expected), f"Invalid {platform} checksum manifest")
    if platform == "windows":
        require(digests[names[1]] == digests[names[2]], "Windows installer alias differs")
    print(f"Verified {len(digests)} {platform} release files")
    return digests


def verify_release(release, platform, digests, draft):
    tag = tag_for(platform)
    require(release["tag_name"] == tag and release["draft"] == draft
            and release["prerelease"] == ("-" in VERSION), f"Unexpected state for {tag}")
    assets = release["assets"]
    require(len(assets) == len(digests) and {a["name"] for a in assets} == set(digests),
            f"Incorrect release assets for {tag}")
    for asset in assets:
        name = asset["name"]
        require(asset["state"] == "uploaded" and asset["digest"] == "sha256:" + digests[name],
                f"GitHub digest mismatch: {tag}/{name}")
        if not draft:
            url = f"https://github.com/{REPO}/releases/download/{tag}/{name}"
            require(asset["browser_download_url"] == url, f"Wrong download link for {name}")


def publish(packages):
    platforms = release_platforms()
    require(set(packages) == set(platforms), "Unexpected release platforms")
    sha = resolve()
    previous = api("releases/latest")["tag_name"]
    require(re.fullmatch(r"v\d+\.\d+\.\d+", previous), "Latest is not a stable Windows release")
    beta = "-" in VERSION
    if not beta:
        require(tuple(map(int, VERSION.split("."))) > tuple(map(int, previous[1:].split("."))),
                "Refusing to downgrade the Windows stable channel")
    drafts = {}
    # Stage and verify every file on GitHub before making any release public.
    # In particular, some old Windows clients can select Setup if Airglow.exe is absent.
    for platform in platforms:
        tag = tag_for(platform)
        title = f"Airglow {VERSION} for {platform.capitalize()}"
        draft = api("releases", "POST", tag_name=tag, target_commitish=sha,
                    name=title, body=notes(platform), draft=True, prerelease=beta,
                    make_latest="false")
        require(draft["draft"] and draft["tag_name"] == tag, f"Expected draft for {tag}")
        url = f"releases/{draft['id']}"
        drafts[platform] = url
        files = [ROOT / "dist" / platform / name for name in packages[platform]]
        subprocess.run(["gh", "release", "upload", tag, "--repo", REPO, *files], check=True)
        verify_release(api(url), platform, packages[platform], True)

    require(resolve() == sha, "Release tags changed during upload")
    for platform, url in drafts.items():
        # Keep /latest and its fixed download aliases exclusively for stable Windows.
        latest = platform == "windows" and not beta
        published = api(url, "PATCH", draft=False, prerelease=beta,
                        make_latest="true" if latest else "false")
        verify_release(published, platform, packages[platform], False)
        expected = tag_for("windows") if latest else previous
        require(api("releases/latest")["tag_name"] == expected, "Unexpected Latest release")
        print(published["html_url"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("resolve", "check", "publish"))
    action = parser.parse_args().action
    if action == "resolve":
        sha = resolve()
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as outputs:
            print(f"sha={sha}\nversion={VERSION}", file=outputs)
            print(f"linux={'true' if 'linux' in release_platforms() else 'false'}", file=outputs)
        return
    packages = {p: check_packages(p, ROOT / "dist" / p) for p in release_platforms()}
    if action == "publish":
        publish(packages)


if __name__ == "__main__":
    main()
