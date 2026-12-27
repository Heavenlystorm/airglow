"""Read the two frozen archives and isolate detector declarations without opening a device."""

from __future__ import annotations

import hashlib
import re
import tarfile
from collections import defaultdict
from dataclasses import dataclass
from pathlib import Path

STABLE = "8e16de27858cf2be6af54a33ce003df74cb9fd3e"
TRIAL = "be4e3c0f38e12f425b4c9a89775046df6ddb4f0f"
DIGESTS = {
    STABLE: "92839b6703e2ff1355adb374dfc92666489fcbe3ac2ed721fa6f0ef1e44845c1",
    TRIAL: "8e2edcb249a02163ddc663356c7ef727c106239bfbaef46938b100e57c9d99bb",
}
CORSAIR = "Controllers/CorsairPeripheralV2Controller/CorsairPeripheralV2"
NZXT = "Controllers/NZXTHue2Controller/NZXTHue2"
DETECTORS = {base + "ControllerDetect.cpp" for base in (CORSAIR, NZXT)}
# These are static device metadata, headers and the JSON type dependency.
# Do not extract driver implementations or any archive-supplied build tools.
TABLE_FILES = (
    "RGBController/RGBController.h",
    "RGBController/RGBControllerInterface.h",
    "RGBController/RGBControllerKeyNames.h",
    "RGBController/RGBControllerKeyNames.cpp",
    "KeyboardLayoutManager/KeyboardLayoutManager.h",
    "dependencies/json/nlohmann/json.hpp",
    CORSAIR + "Devices.h", CORSAIR + "Devices.cpp",
)
NAME = r'[A-Za-z_]\w*'
LITERAL = r'(?:0[xX][\da-fA-F]+|[0-9]+|"[^"\r\n]+")'
DEFINE = re.compile(r'^[ \t]*#[ \t]*define[ \t]+(' + NAME + r')[ \t]+(' + LITERAL + r')(?=\s|$)', re.M)
HID = re.compile(r'^\s*(REGISTER_HID_(?:WRAPPED_)?DETECTOR\w*)\s*\(\s*("[^"]+"|\w+)\s*,(.+)\)\s*;\s*$')


def check(ok, message):
    if not ok:
        raise ValueError(message)


def verify(path: Path, expected: str) -> None:
    with path.open("rb") as f:
        digest = hashlib.sha256()
        for block in iter(lambda: f.read(1024 * 1024), b""):
            digest.update(block)
    check(digest.hexdigest() == expected, f"Unexpected content in {path.name}")


def load(data: Path, revision: str) -> dict[str, str]:
    path = data / f"openrgb-{revision[:7]}.tar.gz"
    verify(path, DIGESTS[revision])
    files = {}
    with tarfile.open(path, "r:gz") as archive:
        for member in archive:
            if not member.isfile() or not member.name.endswith((".h", ".hpp", ".cpp", ".c")):
                continue
            root, _, name = member.name.partition("/")
            check(root == f"OpenRGB-{revision}" and name not in files, "Unexpected archive member")
            files[name] = archive.extractfile(member).read().decode("utf-8-sig", "replace")
    return files


@dataclass
class Entry:
    key: str
    label: str
    path: str
    line: int
    declaration: str
    macro: str
    callback: str
    symbols: dict[str, str]

    @property
    def wrapped(self):
        return "WRAPPED" in self.macro

    @property
    def location(self):
        return f"{self.path}#L{self.line}"


def scan(files):
    """Inventory explicit enabled HID pairs. Skip wildcard, serial and custom registrations."""
    definitions = defaultdict(lambda: defaultdict(set))
    sources = {}
    for path, text in files.items():
        def comment(m):
            return "\n" * m.group().count("\n")

        source = re.sub(r"/\*.*?\*/", comment, text, flags=re.S)
        source = re.sub(r"//[^\n]*", "", source)
        for key, value in DEFINE.findall(source):
            for scope in (path, path.rpartition("/")[0], "*"):
                definitions[scope][key].add(value)
        if path.startswith("Controllers/") and "REGISTER_HID_" in source:
            sources[path] = source

    def symbol(token, path):
        if re.fullmatch(LITERAL, token):
            return token
        for scope in (path, path.rpartition("/")[0], "*"):
            values = definitions[scope].get(token)
            if values:
                return next(iter(values)) if len(values) == 1 else None
        return None

    entries = []
    for path, source in sorted(sources.items()):
        for number, line in enumerate(source.splitlines(), 1):
            m = HID.match(line)
            if not m:
                continue
            macro, name, args = m.groups()
            if "ONLY" in macro or "DISABLED" in macro or "_ANY" in args:
                continue
            callback, vid, pid, *filters = map(str.strip, args.split(","))
            resolved = {t: symbol(t, path) for t in (name, vid, pid, *filters)}
            check(all(resolved.get(t) for t in (name, vid, pid)), f"Unresolved ID in {path}:{number}")
            key = f"{int(resolved[vid], 0):04X}:{int(resolved[pid], 0):04X}"
            entries.append(Entry(key, resolved[name].strip('"'), path, number, line.strip(), macro,
                                 callback, {k: v for k, v in resolved.items() if k != v}))
    return entries


def section(text, marker):
    pattern = r"^" + re.escape(marker) + r"(?!Block)[^\n]*\n\{.*?^\};?"
    found = re.findall(pattern, text, flags=re.S | re.M)
    check(len(found) == 1, f"Expected one definition of {marker!r}")
    return found[0]


def generate(files, entries, destination, policy=None):
    """Reuse the actual registration functions, macros and descriptor comparison from this commit."""
    header = files["DetectionManager.h"]
    impl = files["DetectionManager.cpp"]
    blocks = [line for line in header.splitlines() if
              re.match(r"^#define HID_\w+_ANY\s+", line) or
              re.match(r"^typedef .* HID(?:Wrapped)?DeviceDetectorFunction;", line)]
    check(len(blocks) == 8, "Unexpected HID constants or callback types")
    for cls in ("BasicHIDBlock", "HIDDeviceDetectorBlock", "HIDWrappedDeviceDetectorBlock"):
        blocks.append(section(header, "class " + cls))
    blocks.append(section(impl, "bool BasicHIDBlock::compare("))
    blocks.append(section(impl, "bool BasicHIDBlock::matching_id("))
    blocks.append("class DetectionManager { public: static DetectionManager* get() {"
                  "static DetectionManager m; return &m; }")
    members = [line for line in header.splitlines() if
               re.match(r"\s*(?:void\s+RegisterHID(?:Wrapped)?DeviceDetector\(|"
                        r"std::vector<HID(?:Wrapped)?DeviceDetectorBlock>\s+hid_)", line)]
    check(len(members) == 6, "Unexpected HID registration interface")
    blocks += members + ["};"]
    for kind in ("HIDDeviceDetector", "HIDWrappedDeviceDetector"):
        blocks.append(section(impl, "void DetectionManager::Register" + kind + "("))
        blocks.append(section(header, "class " + kind))
    for macro in sorted({e.macro for e in entries}):
        definition, = [l for l in header.splitlines() if l.startswith("#define " + macro + "(")]
        blocks.append(definition)
    for i, row in enumerate(entries):
        check(re.fullmatch(NAME, row.callback), f"Unexpected callback at {row.location}")
        blocks.append(f"namespace sample_{i} {{")
        for key, value in row.symbols.items():
            check(value and re.fullmatch(NAME, key), f"Unresolved {key} at {row.location}")
            blocks.append(f"constexpr auto {key} = {value};")
        callback = "never_wrapped" if row.wrapped else "never_open"
        blocks.append(f"constexpr auto {row.callback} = {callback};")
        blocks.append(row.declaration)
        blocks.append("}")
    blocks.extend(policy or ["static bool trial_enabled(BasicHIDBlock*) { return true; }"])
    (destination / "registrations.inc").write_text("\n".join(blocks), encoding="utf-8")


def tables(files, destination):
    """Stage selected data tables under known names only. Never unpack arbitrary paths."""
    paths = list(TABLE_FILES)
    if NZXT + "Devices.cpp" in files:
        paths += [NZXT + "Devices.h", NZXT + "Devices.cpp"]
    for name in paths:
        path = destination / ("nlohmann" if name.endswith("/json.hpp") else "") / Path(name).name
        path.parent.mkdir(exist_ok=True)
        check("\ufffd" not in files[name], f"Invalid UTF-8 table {name}")
        path.write_text(files[name], encoding="utf-8", newline="\n")
