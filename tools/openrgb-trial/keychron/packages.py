"""Static detector checks against local package assets. Never run either binary."""

import hashlib
import io
import re
import tarfile
import zipfile

from source import check, verify


def windows(path, digest, label):
    verify(path, digest)
    with zipfile.ZipFile(path) as archive:
        data = archive.read("OpenRGB Windows 64-bit/OpenRGB.exe")
    check(data.startswith(b"MZ") and label.encode() in data and b"QMK Keychron Device" in data,
          "Missing Keychron detector or controller in pinned Windows payload")
    return {"package_sha256": digest, "binary_sha256": hashlib.sha256(data).hexdigest(),
            "label": "literal"}


def bridge_from_deb(path):
    # Read a single regular member from a verified xz-compressed Debian package.
    with path.open("rb") as package:
        check(package.read(8) == b"!<arch>\n", "Expected an ar archive")
        while header := package.read(60):
            check(len(header) == 60 and header[58:] == b"\x60\n", "Invalid ar member")
            size = int(header[48:58])
            check(size >= 0, "Invalid ar member size")
            if header[:16].strip().rstrip(b"/") == b"data.tar.xz":
                with tarfile.open(fileobj=io.BytesIO(package.read(size)), mode="r|xz") as data:
                    for member in data:
                        if member.isfile() and member.name == "./opt/airglow/openrgb/openrgb":
                            return data.extractfile(member).read()
                break
            package.seek(size + size % 2, 1)
    raise ValueError("Missing packaged Linux bridge")


def linux(path, digest, label):
    check(re.fullmatch(r"[a-f0-9]{64}", digest or ""), "Expected a release SHA-256 for --linux-deb")
    verify(path, digest)
    data = bridge_from_deb(path)
    binary = hashlib.sha256(data).hexdigest()
    check(data.startswith(b"\x7fELF") and b"RGBController_QMKKeychron" in data and
          b"QMK Keychron Device" in data, "Missing QMK Keychron adapter in Linux payload")
    form = "literal"
    if label.encode() not in data:
        # The published x86_64 3.5.0 build materializes the detector name as a
        # 16-byte constant and three immediate pieces in the same initializer.
        # Fail on another build until its generated representation is reviewed.
        check(binary == "94a64695851ba56c1ccbf349ed6f60fede294629823ef1e7cfbf6ecb9b65e01b",
              "Review compiler-generated Linux detector name")
        index = data.index(b"/ZMK Key")
        start = index - 6 + int.from_bytes(data[index - 10:index - 6], "little", signed=True)
        suffix = data.index(b"boar", index, index + 48)
        assembled = data[start:start + 16] + data[index:index + 8] + data[suffix:suffix + 4] + data[index - 3:index - 2]
        check(assembled == label.encode(), "Unexpected Linux detector name")
        form = "split"
    return {"package_sha256": digest, "binary_sha256": binary, "label": form}
