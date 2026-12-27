#!/usr/bin/env python3
"""Build standalone x86-64 packages on Ubuntu 22.04. Build tools stay on the builder."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
OUT = ROOT / "dist/linux"
VENDOR = Path(os.environ.get("AIRGLOW_VENDOR_DIR", ROOT / "target/linux-vendor")).resolve()
BRIDGE = VENDOR / "rgb-out/openrgb"
VERSION = re.search(r'^version = "([^"]+)"', (ROOT / "Cargo.toml").read_text(), re.M)[1]
PKG_VERSION = VERSION.replace("-", "~", 1)
APPID = "io.github.Heavenlystorm.Airglow"
RULES = "70-airglow-usb.rules"
RUNTIME_LIBS = """
libX11.so.6 libX11-xcb.so.1 libXcursor.so.1 libXi.so.6 libXrandr.so.2
libXinerama.so.1 libXext.so.6 libXfixes.so.3 libXrender.so.1 libxcb.so.1
libxcb-render.so.0 libxcb-xfixes.so.0 libxkbcommon.so.0 libxkbcommon-x11.so.0
libwayland-client.so.0 libwayland-cursor.so.0 libwayland-egl.so.1
libdbus-1.so.3 libfontconfig.so.1 libpulse.so.0 libudev.so.1
""".split()
# Keep the dynamic loader and the host's libc together. Graphics drivers and the
# desktop compositor come from the OS. iced uses software rendering without a GPU.
BASE = {"libc.so.6", "libm.so.6", "libpthread.so.0", "libdl.so.2", "librt.so.1",
        "libresolv.so.2", "libutil.so.1", "libmvec.so.1", "ld-linux-x86-64.so.2"}
UPSTREAM = {
    "openrgb-src": ("OpenRGB", "8e16de27858cf2be6af54a33ce003df74cb9fd3e"),
    "hidapi-src": ("hidapi-hotplug", "238df449ecc0a56a70a3c8f4ebf46bb46857af27"),
}
LD_ENV = dict(os.environ, LD_LIBRARY_PATH=str(VENDOR / "bridge/lib"))


def run(*args, **kwargs):
    return subprocess.run([str(x) for x in args], check=True, **kwargs)


def output(*args, **kwargs) -> str:
    return run(*args, stdout=subprocess.PIPE, text=True, **kwargs).stdout


def write(path: Path, text: str, mode=0o644):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    path.chmod(mode)


def copy(src: Path, dst: Path, mode=0o644):
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dst)
    dst.chmod(mode)


def sha(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def hid_matches(vid: str, pid: str, interface: int | None) -> list[str]:
    # USB device and USB interface attributes live on *different* ancestors.
    # A udev rule's ATTRS predicates must all match the same ancestor.
    # Use a private, per-event property and a second rule, never PROGRAM/RUN.
    marker = f"{vid}:{pid}"
    number = "" if interface is None else f'ATTRS{{bInterfaceNumber}}=="{interface:02x}", '
    return [
        f'SUBSYSTEM=="hidraw", ATTRS{{idVendor}}=="{vid}", ATTRS{{idProduct}}=="{pid}", '
        f'ENV{{.AIRGLOW_HID}}="{marker}"',
        f'SUBSYSTEM=="hidraw", ENV{{.AIRGLOW_HID}}=="{marker}", ATTRS{{bInterfaceClass}}=="03", '
        f'ATTRS{{bInterfaceProtocol}}=="00", {number}TAG+="uaccess"',
    ]


# Privileged changes need an independent packaging check. An accidental
# addition to the application catalog must not grant an extra hidraw node.
# Values are (route, interface, number of addressable ports).
HID_GRANTS = {
    "03F0:028E": ("battery-query", 2, 0), "03F0:048E": ("battery-query", 2, 0),
    "0CF2:A106": ("fixed-color", 1, 4), "1E71:201D": ("fixed-color", 0, 4),
    "1038:1870": ("volatile-zones", 3, 3),
    "041E:3247": ("profile-light-switch", 4, 0),
    "258A:2024": ("battery-query", 2, 0), "264A:2329": ("status-query", 0, 0),
    **{key: ("passive-telemetry", None, 0)
       for key in ("0C70:F00E", "0C70:F010", "0C70:F012", "3904:F001")},
    **{"264A:" + pid: ("direct-color", 0, 5) for pid in ("232C", "232D", "232E", "233A")},
    **{"1E71:" + pid: ("status-query", 1, 0) for pid in ("3008", "300C", "300E", "3014")},
}
NO_GRANT = {
    "lianli-fan-snapshot": 0, "identity-only": 0, "hwmon": 0, "headset-sysfs": 0, "openrazer-battery": 0,
    "eruption-battery-broadcast": 0, "openrazer-static": 1, "openrazer-scroll-color": 1,
}


def catalog(name: str):
    return json.loads((ROOT / "hardware" / (name + ".json")).read_text(encoding="utf-8"))


def probe_catalog() -> dict[str, dict]:
    probes = {}
    for family, vendor, detector in (("logitech", "046D", "Logitech HID++ 2.0"),
                                     ("keychron", "3434", "Keychron RGB QMK/ZMK Keyboard")):
        registry = catalog(family)
        if (registry["schema"] != f"airglow.{family}.v1" or registry["vendor_id"] != vendor
                or registry["detector"] != detector or registry["openrgb_revision"] != UPSTREAM["openrgb-src"][1]
                or not registry["devices"]):
            raise ValueError("Unexpected USB bridge registry or revision")
        for device in registry["devices"]:
            product = vendor + ":" + device["product_id"]
            if product in probes:
                raise ValueError("Duplicate bridge product")
            requirement = ("Requires a positive Keychron RGB firmware handshake and a nonempty LED layout."
                           if family == "keychron" else device["note"])
            probes[product] = dict(id=product, model=device["model"], detector=detector, requirement=requirement,
                                   path="openrgb-feature-probe", hidraw=False, linux_access="optional-per-product")
    return probes


def unique_fields(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("Duplicate USB receipt field")
    return obj


def usb_review(text: str) -> tuple[dict[str, int | None], set[str]]:
    review = json.loads(text, object_pairs_hook=unique_fields)
    if (not isinstance(review, dict)
            or set(review) != {"schema", "app_version", "platform", "physical_tests_inferred", "devices"}
            or review["schema"] != "airglow.usb-review.v1" or review["app_version"] != VERSION
            or review["platform"] != "linux" or review["physical_tests_inferred"] is not False
            or not isinstance(review["devices"], list) or not 1 <= len(review["devices"]) <= 512):
        raise ValueError("Invalid USB profile receipt")
    probes = probe_catalog()
    seen, direct, optional = set(), {}, set()
    for row in review["devices"]:
        product = row.get("id") if isinstance(row, dict) else None
        if (not isinstance(product, str) or not re.fullmatch(r"[A-F0-9]{4}:[A-F0-9]{4}", product)
                or product in seen or set(product.split(":")) & {"0000", "FFFF"}):
            raise ValueError("Invalid or duplicate USB product")
        seen.add(product)
        if type(row.get("hidraw")) is not bool:
            raise ValueError("Invalid USB permission flag")
        if product in probes:
            if row != probes[product]:
                raise ValueError("USB probe differs from its reviewed bridge registry")
            optional.add(product.lower())
            continue
        if (set(row) != {"id", "model", "path", "interface", "ports", "hidraw", "local_lhm", "charge"}
                or not isinstance(row["model"], str) or not row["model"].strip()
                or not isinstance(row["path"], str)
                or row["interface"] is not None and type(row["interface"]) is not int
                or type(row["ports"]) is not int or type(row["local_lhm"]) is not bool
                or type(row["charge"]) is not bool):
            raise ValueError("Unexpected USB device metadata")
        route, number, ports = row["path"], row["interface"], row["ports"]
        if product in HID_GRANTS:
            if not row["hidraw"] or (route, number, ports) != HID_GRANTS[product]:
                raise ValueError("Unauthorized USB interface or route")
            direct[product.lower()] = number
        elif route == "lianli-fan-snapshot":
            if product != "0416:7395" or number != 1 or ports != 0 or row["hidraw"]:
                raise ValueError("Invalid local Lian Li daemon profile")
        elif (row["hidraw"] or NO_GRANT.get(route) != ports
              or number != (0 if product == "1532:0F3C" and route == "hwmon" else None)):
            raise ValueError("Unexpected route for a device without a HID grant")
    if set(direct) != {key.lower() for key in HID_GRANTS} or optional != {key.lower() for key in probes}:
        raise ValueError("Missing or unexpected USB profile catalog")
    return direct, optional


def install_usb_rules(tree: Path, raw: str, native: str, hidraw: str, review: str):
    direct, optional = usb_review(review)
    if sorted(native.splitlines()) != sorted(row["id"].lower() for row in catalog("native")):
        raise ValueError("Native USB permissions differ from the reviewed product registry")
    rules, ids = usb_rules(raw, native, hidraw, direct)
    if optional.intersection(ids.splitlines()):
        raise ValueError("Optional probe overlaps an installed rule. Recheck the backend pin.")
    opt = tree / "opt/airglow"
    write(opt / "usb-ids", ids)
    write(opt / "hidraw-only-ids", "".join(pair + "\n" for pair in sorted(direct)))
    write(opt / "usb-review.json", review.strip() + "\n")
    write(tree / "usr/lib/udev/rules.d" / RULES, rules)
    # Off the udev search path. These templates stay inert until the owner
    # explicitly enables one per-product link under /run for this boot.
    for pair in sorted(optional):
        vid, pid = pair.split(":")
        match = hid_matches(vid, pid, None)
        body = [f"# Optional OpenRGB probe for {pair}. Review with airglow --usb-setup {pair}."]
        body.extend('ACTION=="add|change", ' + line for line in match)
        write(opt / "optional-usb" / f"70-airglow-{vid}-{pid}.rules", "\n".join(body) + "\n")
    return ids


def usb_rules(raw: str, native: str, hidraw: str | None = None,
              interfaces: dict[str, int | None] | None = None) -> tuple[str, str]:
    # Only the upstream USB match form with both literal IDs is accepted. Never
    # ship its generic i2c-*, /dev/port, serial, LED class, or wildcard matches.
    pattern = re.compile(
        r'^SUBSYSTEMS=="usb\|hidraw", ATTRS\{idVendor\}=="([0-9a-f]{4})", '
        r'ATTRS\{idProduct\}=="([0-9a-f]{4})", TAG\+="uaccess"(?:, TAG\+="[^"]*")?$',
        re.I,
    )
    pairs = {tuple(x.lower() for x in match.groups()) for line in raw.splitlines()
             if (match := pattern.fullmatch(line.strip()))}
    if any(v in {"0000", "ffff"} or p in {"0000", "ffff"} for v, p in pairs):
        raise ValueError("Placeholder ID in upstream USB list")
    if len(pairs) < 1000:
        raise ValueError(f"Unexpected OpenRGB device list ({len(pairs)} USB pairs)")
    # Keep hardware detection and permissions on a single catalog. The binary
    # prints only compiled-in IDs, even when the builder has no USB bus.
    ids = native.splitlines()
    if not ids or len(ids) != len(set(ids)) or len(ids) > 1024:
        raise ValueError("Invalid native USB catalog")
    for entry in ids:
        if not re.fullmatch(r"[a-f0-9]{4}:[a-f0-9]{4}", entry) or set(entry.split(":")) & {"0000", "ffff"}:
            raise ValueError(f"Invalid native USB product {entry}")
        pairs.add(tuple(entry.split(":")))
    # Extra opt-in direct controller sessions require only
    # their exact hidraw nodes. Never grant the raw USB device for these additions.
    extra: set[tuple[str, str]] = set()
    if hidraw is not None:
        candidates = hidraw.splitlines()
        if not candidates or len(candidates) > 256 or len(set(candidates)) != len(candidates):
            raise ValueError("Invalid hidraw catalog")
        for entry in candidates:
            if not re.fullmatch(r"[a-f0-9]{4}:[a-f0-9]{4}", entry):
                raise ValueError("Invalid hidraw product")
            vid, pid = entry.split(":")
            if {vid, pid} & {"0000", "ffff"} or (vid, pid) in pairs:
                raise ValueError("Unexpected or overlapping hidraw product")
            extra.add((vid, pid))
        if (interfaces is None or set(candidates) != set(interfaces)
                or interfaces != {key.lower(): grant[1] for key, grant in HID_GRANTS.items()}
                or any(n is not None and type(n) is not int for n in interfaces.values())):
            raise ValueError("The HID-only list differs from the USB review")
    elif interfaces is not None:
        raise ValueError("Missing HID-only list")
    lines = [
        '# Airglow. Exact USB products from the pinned bridge and direct drivers.',
        'ACTION!="add|change", GOTO="airglow_end"',
        'SUBSYSTEM!="hidraw|usb", GOTO="airglow_end"',
    ]
    for vendor, product in sorted(pairs | extra):
        if (vendor, product) in extra:
            lines.extend(hid_matches(vendor, product, interfaces[f"{vendor}:{product}"]))
            continue
        lines.append(f'SUBSYSTEM=="hidraw", ATTRS{{idVendor}}=="{vendor}", '
                     f'ATTRS{{idProduct}}=="{product}", TAG+="uaccess"')
        lines.append(f'SUBSYSTEM=="usb", ENV{{DEVTYPE}}=="usb_device", ATTR{{idVendor}}=="{vendor}", '
                     f'ATTR{{idProduct}}=="{product}", TAG+="uaccess"')
    lines.append('LABEL="airglow_end"')
    return "\n".join(lines) + "\n", "".join(f"{v}:{p}\n" for v, p in sorted(pairs | extra))


def dependencies(binary: Path) -> dict[str, Path]:
    result = {}
    for line in output("ldd", binary, env=LD_ENV).splitlines():
        if "not found" in line:
            raise RuntimeError(f"{binary} needs {line}")
        match = re.match(r"\s*(\S+) => (/\S+) \(", line)
        if match and match[1] not in BASE:
            result[match[1]] = Path(match[2])
    return result


def shared_objects(app: Path, bridge: Path) -> dict[str, Path]:
    cache = {}
    for line in output("/sbin/ldconfig", "-p").splitlines():
        match = re.match(r"\s*(\S+) \(.*x86-64.*\) => (/\S+)", line)
        if match:
            cache.setdefault(match[1], Path(match[2]))
    common = dependencies(app)
    for name in RUNTIME_LIBS:
        common[name] = cache[name]
        common.update(dependencies(cache[name]))
    vendor = dependencies(bridge)
    # Keep Qt and the bridge's graphics stack out of the app's library search path.
    for name, path in common.items():
        copy(path, app.parent / "lib" / name)
    for name, path in vendor.items():
        if name not in common:
            copy(path, bridge.parent / "lib" / name)
    # Qt ships with a local-only RUNPATH and PulseAudio points at the builder's
    # private library directory. Both override inherited search paths.
    for libdir, search in ((app.parent / "lib", "$ORIGIN"),
                           (bridge.parent / "lib", "$ORIGIN:$ORIGIN/../../lib")):
        for library in libdir.iterdir():
            if output("patchelf", "--print-rpath", library).strip():
                run("patchelf", "--force-rpath", "--set-rpath", search, library)
    run("patchelf", "--force-rpath", "--set-rpath", "$ORIGIN/lib", app)
    run("patchelf", "--force-rpath", "--set-rpath", "$ORIGIN/lib:$ORIGIN/../lib", bridge)
    for exe in (app, bridge):
        report = output("ldd", exe, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"})
        for line in report.splitlines():
            if "not found" in line:
                raise RuntimeError(line)
            if " => " in line and line.split()[0] not in BASE and str(app.parent) not in line:
                raise RuntimeError(f"Non-private library in {exe}: {line}")
    return common | vendor


def collect_notices(doc: Path, libraries: dict[str, Path]):
    copy(ROOT / "LICENSE", doc / "LICENSE")
    copy(ROOT / "THIRD_PARTY_NOTICES.md", doc / "THIRD_PARTY_NOTICES.md")
    for path in (ROOT / "licenses").glob("*.txt"):
        copy(path, doc / "licenses" / path.name)
    sources = []
    for directory, (project, rev) in UPSTREAM.items():
        tree = VENDOR / directory
        if output("git", "-C", tree, "rev-parse", "HEAD").strip() != rev:
            raise RuntimeError(f"Unexpected {project} source")
        run("git", "-C", tree, "diff", "--quiet", "HEAD", "--")
        for license_file in tree.glob("LICENSE*"):
            if license_file.is_file():
                copy(license_file, doc / project / license_file.name)
        sources.append(f"{project} https://codeberg.org/OpenRGB/{project}/src/commit/{rev}")
    # Package ownership is authoritative even on a usr-merged builder. Resolve
    # links and look up the 64-bit library file names in one dpkg-query pass.
    bundled = {p.resolve() for p in libraries.values() if not p.is_relative_to(VENDOR)}
    bundled.add(Path("/usr/bin/xdg-open"))
    owners = {}
    for listing in Path("/var/lib/dpkg/info").glob("*.list"):
        for filename in listing.read_text(errors="replace").splitlines():
            path = Path(filename)
            if path.name and (path in bundled or (filename.startswith("/lib/") and
                                                    Path("/usr" + filename) in bundled)):
                owners[path.resolve()] = listing.stem
    if missing := bundled - owners.keys():
        raise ValueError(f"Missing package owners for {missing}")
    for package in sorted(set(owners.values()) | {"xkb-data", "libx11-data"}):
        name = package.split(":")[0]
        copy(Path("/usr/share/doc") / name / "copyright", doc / "libraries" / name / "copyright")
        source = output("dpkg-query", "-W", "-f=${source:Package} ${source:Version}", package)
        sources.append(f"{package} Ubuntu source {source}")
    for common in Path("/usr/share/common-licenses").iterdir():
        if common.is_file():
            copy(common, doc / "common-licenses" / common.name)
    write(doc / "sources.txt", "\n".join(sources) + "\n")
    for filename in ("build-deps.sh", "build-bridge.sh", "prepare-bridge.py", "build.py", "source-bundle.py", "guides.py"):
        copy(HERE / filename, doc / "build" / filename)
    copy(ROOT / "installer/public-guides.txt", doc / "build/public-guides.txt")


def stage(tree: Path, executable: Path):
    from guides import public_guides

    if output(executable, "--version").strip() != f"Airglow {VERSION}":
        raise RuntimeError("The Linux executable and workspace versions differ. Rebuild before packaging.")
    opt = tree / "opt/airglow"
    app, bridge = opt / "airglow-ui", opt / "openrgb/openrgb"
    copy(executable, app, 0o755)
    copy(BRIDGE, bridge, 0o755)
    run("strip", "--strip-unneeded", bridge)
    libs = shared_objects(app, bridge)
    copy(Path("/usr/bin/xdg-open"), opt / "libexec/xdg-open", 0o755)
    bindir = tree / "usr/bin"
    bindir.mkdir(parents=True)
    # Minimal desktops can provide an X server without its local keyboard
    # database. Prefer the system's layout when present, preserving overrides.
    shutil.copytree("/usr/share/X11/xkb", opt / "share/X11/xkb",
                    ignore=shutil.ignore_patterns("compiled"))
    shutil.copytree("/usr/share/X11/locale", opt / "share/X11/locale")
    write(bindir / "airglow", """#!/bin/sh
if [ -z "$XKB_CONFIG_ROOT" ] && [ ! -d /usr/share/X11/xkb ]; then
    export XKB_CONFIG_ROOT=/opt/airglow/share/X11/xkb
fi
if [ -z "$XLOCALEDIR" ] && [ ! -f /usr/share/X11/locale/compose.dir ]; then
    export XLOCALEDIR=/opt/airglow/share/X11/locale
fi
exec /opt/airglow/airglow-ui "$@"
""", 0o755)
    raw = output(bridge, "--print-udev-rules")
    for product in ("2011", "2019", "201f"):
        if not any('idVendor}=="1e71"' in line and f'idProduct}}=="{product}"' in line
                   and "sixchannel" in line for line in raw.splitlines()):
            raise RuntimeError(f"Hybrid controller {product} is missing the SDK RGB path")
    hidraw = output(app, "--print-hidraw-ids")
    ids = install_usb_rules(tree, raw, output(app, "--print-native-usb-ids"), hidraw,
                            output(app, "--print-usb-review"))
    print(f"Bundling {len(ids.splitlines())} distinct USB IDs and {len(libs)} shared libraries")
    share = tree / "usr/share"
    for desktop in HERE.glob("*.desktop"):
        run("desktop-file-validate", desktop)
        copy(desktop, share / "applications" / desktop.name)
    meta = HERE / f"{APPID}.metainfo.xml"
    run("appstreamcli", "validate", "--no-net", meta)
    copy(meta, share / "metainfo" / meta.name)
    # Catalog checks load usb_rules on a clean runner without image libraries.
    from PIL import Image

    icon = Image.open(ROOT / "airglow.ico").convert("RGBA")
    for size in (32, 48, 64, 128, 256):
        target = share / f"icons/hicolor/{size}x{size}/apps/{APPID}.png"
        target.parent.mkdir(parents=True, exist_ok=True)
        icon.resize((size, size), Image.Resampling.LANCZOS if hasattr(Image, "Resampling") else Image.LANCZOS).save(target)
    # Minimal Debian/Ubuntu images discard optional documentation at unpack
    # time. Keep the same complete license tree on both package formats.
    collect_notices(share / "licenses/airglow", libs)
    copy(ROOT / "LICENSE", share / "doc/airglow/copyright")
    for guide in public_guides(ROOT):
        copy(guide, share / "doc/airglow" / guide.name)


def set_format(tree: Path, kind: str):
    opt = tree / "opt/airglow"
    write(opt / "package-format", kind + "\n")
    write(opt / "version", VERSION + "\n")
    write(opt / "SHA256SUMS", "".join(f"{sha(p)}  {p.relative_to(opt)}\n"
          for p in sorted(opt.rglob("*")) if p.is_file() and p != opt / "SHA256SUMS"))


def refresh_script() -> str:
    # Removal runs after /opt has gone. Preserve the exact HID-only scope in
    # the script itself, independent of the installed rule or user settings.
    script = (HERE / "refresh-usb.sh").read_text(encoding="utf-8")
    marker = "        *) continue ;; # @HID_SCOPES@"
    if script.count(marker) != 1 or not HID_GRANTS:
        raise ValueError("Missing or ambiguous USB refresh scopes")
    branches = []
    for pair, (_, interface, _) in sorted(HID_GRANTS.items()):
        if (not re.fullmatch(r"[0-9A-F]{4}:[0-9A-F]{4}", pair)
                or set(pair.split(":")) & {"0000", "FFFF"}
                or interface is not None and (type(interface) is not int or not 0 <= interface <= 255)):
            raise ValueError("Invalid USB refresh scope")
        scope = "any" if interface is None else f"{interface:02x}"
        branches.append(f"        {pair.lower()}) scope={scope} ;;")
    return script.replace(marker, "\n".join(branches))


def build_deb(tree: Path, root: Path) -> Path:
    set_format(tree, "deb")
    control = tree / "DEBIAN"
    size = int(output("du", "-sk", tree).split()[0])
    write(control / "control", f"""Package: airglow
Version: {PKG_VERSION}
Architecture: amd64
Section: utils
Priority: optional
Installed-Size: {size}
Maintainer: Heavenlystorm <Heavenlystorm@users.noreply.github.com>
Homepage: https://github.com/Heavenlystorm/airglow
Depends: libc6 (>= 2.35)
Description: Desktop RGB lighting, PC layout and cooling monitor
 Includes Airglow, OpenRGB, device permissions and the application runtime.
 Use Airglow Preview to explore the controls without writing to hardware.
""")
    refresh = refresh_script()
    write(control / "postinst", refresh, 0o755)
    # On a real removal refresh devices while we still know their exact IDs.
    write(control / "prerm", """#!/bin/sh
set -eu
[ "$1" = remove ] || exit 0
[ ! -f /opt/airglow/usb-ids ] || install -m 600 /opt/airglow/usb-ids /run/airglow-uninstall.ids
""", 0o755)
    write(control / "postrm", """#!/bin/sh
[ "$1" = remove ] || exit 0
trap 'rm -f /run/airglow-uninstall.ids' EXIT
""" + refresh.replace("/opt/airglow/usb-ids", "/run/airglow-uninstall.ids"), 0o755)
    package = root / f"Airglow-Setup-{VERSION}-linux-x86_64.deb"
    run("dpkg-deb", "--root-owner-group", "-Zxz", "-z5", "--build", tree, package)
    return package


def build_rpm(tree: Path, root: Path) -> Path:
    set_format(tree, "rpm")
    top = root / "rpmbuild"
    top.mkdir()
    refresh = refresh_script().replace("%", "%%")
    spec = top / "airglow.spec"
    # RPM handles the install tree as prebuilt data. Do not let brp-strip modify
    # the binaries or generate dependencies on private shared objects.
    write(spec, f"""%global __os_install_post %{{nil}}
%global debug_package %{{nil}}
Name: airglow
Version: {PKG_VERSION}
Release: 1
Summary: Desktop RGB lighting, PC layout and cooling monitor
License: MIT AND GPL-2.0-or-later AND LGPL-3.0-only AND LicenseRef-bundled-libraries
URL: https://github.com/Heavenlystorm/airglow
AutoReqProv: no
Requires: glibc >= 2.35
%description
Includes Airglow, OpenRGB, device permissions and all application libraries.
%install
mkdir -p "%{{buildroot}}"
cp -a "{tree}/opt" "{tree}/usr" "%{{buildroot}}/"
%post
{refresh}
%preun
if [ "$1" = 0 ] && [ -f /opt/airglow/usb-ids ]; then
    install -m 600 /opt/airglow/usb-ids /run/airglow-uninstall.ids
fi
%postun
[ "$1" = 0 ] || exit 0
trap 'rm -f /run/airglow-uninstall.ids' EXIT
{refresh.replace('/opt/airglow/usb-ids', '/run/airglow-uninstall.ids')}
%files
%defattr(-,root,root,-)
/opt/airglow
/usr/bin/airglow
/usr/lib/udev/rules.d/70-airglow-usb.rules
%license /usr/share/licenses/airglow
%doc /usr/share/doc/airglow
/usr/share/applications/*.desktop
/usr/share/icons/hicolor/*/apps/{APPID}.png
/usr/share/metainfo/{APPID}.metainfo.xml
""")
    run("rpmbuild", "--define", f"_topdir {top}", "--define", "_smp_build_ncpus 3", "-bb", spec)
    built, = (top / "RPMS").rglob("*.rpm")
    package = root / f"Airglow-Setup-{VERSION}-linux-x86_64.rpm"
    built.rename(package)
    return package


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--skip-build", action="store_true", help="use prepared release binaries")
    args = parser.parse_args()
    if os.uname().machine != "x86_64" or os.geteuid() == 0:
        parser.error("Build as an ordinary user in an x86-64 Ubuntu 22.04 environment")
    if not args.skip_build:
        run("cargo", "build", "--locked", "--release", "-p", "airglow-ui", cwd=ROOT)
        run("bash", HERE / "build-bridge.sh")
    OUT.mkdir(parents=True, exist_ok=True)
    os.umask(0o022)
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
        root = Path(tmp)
        tree = root / "stage"
        stage(tree, ROOT / "target/release/airglow-ui")
        packages = [build_rpm(tree, root), build_deb(tree, root)]
        sums = "".join(f"{sha(p)}  {p.name}\n" for p in packages)
        for package in packages:
            package.replace(OUT / package.name)
        write(OUT / "SHA256SUMS", sums)
        print(sums)


if __name__ == "__main__":
    main()
