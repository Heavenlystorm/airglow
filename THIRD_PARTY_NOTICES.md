# Third-party notices

Airglow is [MIT licensed](LICENSE). The following inventory covers the 3.4.0 beta.
License texts are included in [licenses](licenses/). Backends are independent programs.
Airglow communicates with them through their local HTTP and SDK interfaces.

## Linux desktop packages

The DEB and RPM include a private [OpenRGB 1.1](https://codeberg.org/OpenRGB/OpenRGB/src/commit/8e16de27858cf2be6af54a33ce003df74cb9fd3e)
build and [hidapi-hotplug 0.15.0](https://codeberg.org/OpenRGB/hidapi-hotplug/src/commit/238df449ecc0a56a70a3c8f4ebf46bb46857af27).
Airglow changes the registration name of three six-channel NZXT controllers so the
OpenRGB lighting detector can stay enabled while Airglow handles their fans.
The change is in `installer/linux/prepare-bridge.py`. The bridge is a separate
process and retains its upstream GPL license.

Runtime libraries come from Ubuntu 22.04. Each installation includes the source
versions, package copyright notices, upstream license texts and build scripts
under `/usr/share/doc/airglow/` (DEB) or `/usr/share/licenses/airglow/` (RPM). The accompanying
`Airglow-3.4.0-beta.1-linux-sources.tar.gz` contains the exact OpenRGB and hidapi
source trees, the downstream patch, Ubuntu source packages and the Airglow sources.
The two installers use the same libraries. Windows hardware tools are absent on Linux.

## Windows full installer

- **Unmodified upstream releases.** Every payload is the exact release asset published
  by its upstream project. Airglow does not patch, recompile or repackage the files
  inside them.
- **Pins and verification.** Versions, download URLs and SHA-256 hashes are pinned in
  [`crates/airglow-setup/payload.lock.json`](crates/airglow-setup/payload.lock.json).
  The setup helper verifies each payload's SHA-256 before unpacking it.
- **Where the files go.** The helper extracts LibreHardwareMonitor and OpenRGB into
  `%ProgramFiles%\Airglow\Backend\LibreHardwareMonitor` and
  `%ProgramFiles%\Airglow\Backend\OpenRGB`, and runs the PawnIO installer, which installs
  the driver to `%ProgramFiles%\PawnIO` and the Windows driver store. When OpenRGB is
  selected and the Microsoft Visual C++ runtime is missing or older than 14.44, it also
  runs Microsoft's `vc_redist.x64.exe`, which installs the runtime DLLs into
  `%SystemRoot%\System32`.
- **Local changes.** The helper creates or merges `LibreHardwareMonitor.config`
  to point LibreHardwareMonitor's
  web server at `127.0.0.1:8085` and start it minimized to the tray. Existing LHM
  settings, including Basic Auth settings, are preserved. The helper adds
  `AirglowOpenRGB.exe` beside OpenRGB. This Airglow launcher uses a separate
  `Backend\OpenRGBProfile\OpenRGB` profile. The upstream binaries remain unchanged.
- **Notices on disk.** The installer places this file, `LICENSE`, `licenses/` and the
  full install guide in the Airglow app folder (`%LOCALAPPDATA%\Programs\Airglow`). The
  portable zip and the helper pack include `LICENSE`, this file and `licenses/` too. The
  standalone `Airglow.exe` download contains only Airglow and its embedded fonts; its
  notices are in this repository and linked from the release notes.

### Loopback and privilege notes

- **Loopback only.** LibreHardwareMonitor's web server is configured with
  `listenerIp = 127.0.0.1` on port `8085`. OpenRGB is started with
  `--server --server-host 127.0.0.1 --server-port 6742 --noautoconnect`. Neither server
  is reachable from other PCs, and no inbound firewall rule is needed for them.
- **Local processes can reach them.** Loopback is not authentication: any program
  running on the PC can connect to ports 8085 and 6742, whatever account it runs under.
  LibreHardwareMonitor supports optional HTTP Basic Auth, and the setup helper preserves
  existing LHM authentication settings when it merges `LibreHardwareMonitor.config`;
  OpenRGB's SDK server has no authentication.
- **Privileges.** Airglow is a per-user app, while `Airglow Sensors` and
  `Airglow OpenRGB` are Task Scheduler entries created for the installing account with
  the highest available privileges, running from the admin-owned
  `%ProgramFiles%\Airglow\Backend` folder. PawnIO is a kernel driver installed by its
  official installer.
- **Removal.** Uninstalling Airglow stops the tasks and removes the managed backend but
  leaves the PawnIO driver installed by default, because other hardware tools can share
  it. `AirglowSetup.exe --uninstall --remove-pawnio` removes PawnIO on request.

More detail is in [docs/FULL_INSTALL.md](https://github.com/Heavenlystorm/airglow/blob/main/docs/FULL_INSTALL.md#loopback-and-security).

## Bundled backend payloads

| Component | Version | License | Upstream source | Release asset | SHA-256 | Size |
| --- | --- | --- | --- | --- | --- | --- |
| LibreHardwareMonitor | 0.9.6 | MPL-2.0 | [LibreHardwareMonitor `v0.9.6`](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/tree/v0.9.6) | [`LibreHardwareMonitor.zip`](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/releases/download/v0.9.6/LibreHardwareMonitor.zip) | `086d9f1b5a99e643edc2cfaaac16051685b551e4c5ac0b32a57c58c0e529c001` | 6,632,626 bytes |
| PawnIO | 2.2.0 | Driver/library source: GPL-2.0-or-later with the PawnIO special exception; signed official installer (`PawnIO_setup.exe`) redistributed unmodified per `PawnIO.Setup` | [PawnIO `2.2.0`](https://github.com/namazso/PawnIO/tree/2.2.0) (driver, PawnIOLib, tooling); [PawnIO.Setup `2.2.0`](https://github.com/namazso/PawnIO.Setup/releases/tag/2.2.0) (official signed installer) | [`PawnIO_setup.exe`](https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe) | `1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032` | 3,410,960 bytes |
| OpenRGB | 1.1 (commit `8e16de2`) | GPL-2.0-or-later | [OpenRGB `release_1.1`](https://github.com/CalcProgrammer1/OpenRGB/tree/release_1.1) ([commit `8e16de2`](https://github.com/CalcProgrammer1/OpenRGB/tree/8e16de2), [release notes](https://codeberg.org/OpenRGB/OpenRGB/releases/tag/release_1.1)) | [`OpenRGB_1.1_Windows_64_8e16de2.zip`](https://github.com/CalcProgrammer1/OpenRGB/releases/download/release_1.1/OpenRGB_1.1_Windows_64_8e16de2.zip) | `63291726c6fc84eb479ef2ee752e97e1187f6ce9c49fd27eee40ded588a8172a` | 22,019,605 bytes |

| Microsoft Visual C++ v14 Redistributable (x64) | 14.52.37025 | Microsoft software license terms for the Visual C++ runtime (proprietary, redistributable) | Microsoft, [latest supported Visual C++ Redistributable downloads](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist) | [`vc_redist.x64.exe`](https://download.visualstudio.microsoft.com/download/pr/c5d455ba-0384-409f-a5c4-c8faba4b0205/7ACA0477C32519E54D888102ECF02495C8C05F83D61858A73BF75958DDC29835/VC_redist.x64.exe) | `7aca0477c32519e54d888102ecf02495c8c05f83d61858a73bf75958ddc29835` | 18,863,152 bytes |

All four assets were downloaded and hashed while preparing this notice; each hash
matched the pin in `payload.lock.json`.

Notes on each payload:

- **LibreHardwareMonitor** is a Windows hardware monitoring application. Airglow uses its
  Remote Web Server for sensors and fan control. The archive also contains third-party
  libraries, listed below. Source for the release is the `v0.9.6` tag above.
- **PawnIO** is a kernel driver with a user-mode helper. The payload is the official
  digitally signed `PawnIO_setup.exe` installer from `namazso/PawnIO.Setup` (redistributed
  unmodified), which Airglow runs silently (`-install -silent`). The driver itself is not
  unpacked by Airglow; the official installer puts it in place. Corresponding source for
  PawnIO 2.2.0 is at the `2.2.0` tag of `namazso/PawnIO` above.
- **OpenRGB** is an RGB lighting controller. Airglow runs it headless as an SDK server.
  The Windows archive is a Qt application with bundled Qt and support DLLs, listed below.
  Corresponding source for the release is tag `release_1.1` (commit `8e16de2`) above.
- **Microsoft Visual C++ Redistributable** is Microsoft's installer for the C++ runtime
  DLLs (`msvcp140.dll`, `vcruntime140.dll` and related files) that OpenRGB.exe and its Qt
  DLLs load. It is closed-source Microsoft software, Copyright (c) Microsoft Corporation,
  and is redistributed unmodified as the digitally signed file Microsoft publishes. The
  build checks that its Authenticode signature is valid and issued to Microsoft
  Corporation. Airglow runs it silently (`/install /quiet /norestart`) only when the
  runtime is missing or older than 14.44. It is covered by Microsoft's own license terms
  for the Visual C++ runtime, which the installer carries; it is not covered by Airglow's
  MIT license or any of the open-source licenses in `licenses/`.

## Inside the LibreHardwareMonitor 0.9.6 archive

The base license of LibreHardwareMonitor is MPL-2.0
([`licenses/MPL-2.0.txt`](licenses/MPL-2.0.txt)). The archive's own files are covered by
that license. The archive also carries these third-party libraries:

| Library | Version | License | License file |
| --- | --- | --- | --- |
| Aga.Controls | bundled with LHM | BSD-2-Clause (Copyright (c) 2009 Andrey Gliznetsov) | [`BSD-2-Clause-Aga.Controls.txt`](licenses/BSD-2-Clause-Aga.Controls.txt) |
| BlackSharp.Core | 1.0.7 (`c70b735c`) | MPL-2.0 (Copyright Florian K.) | [`MPL-2.0.txt`](licenses/MPL-2.0.txt) |
| DiskInfoToolkit | 1.1.2 (`25319eae`) | MPL-2.0 (Copyright Florian K.) | [`MPL-2.0.txt`](licenses/MPL-2.0.txt) |
| RAMSPDToolkit-NDD | 1.4.2 (`3b47b960`) | MPL-2.0 (Copyright Florian K.) | [`MPL-2.0.txt`](licenses/MPL-2.0.txt) |
| HidSharp | 2.6.4 | Apache-2.0 (Copyright 2010-2025 James F. Bellinger) | [`Apache-2.0.txt`](licenses/Apache-2.0.txt) |
| OxyPlot / OxyPlot.WindowsForms | 2.2.0 (`74d1600e`) | MIT (Copyright (c) 2014-2022 OxyPlot contributors) | [`MIT-third-party.txt`](licenses/MIT-third-party.txt) |
| TaskScheduler (`Microsoft.Win32.TaskScheduler.dll`) | 2.12.2 | MIT (Copyright (c) 2002-2025 David Hall) | [`MIT-third-party.txt`](licenses/MIT-third-party.txt) |
| Microsoft .NET runtime libraries (`System.*.dll`, `Microsoft.Bcl.*.dll`) | shipped with LHM 0.9.6 | MIT (Copyright (c) .NET Foundation and Contributors) | [`MIT-third-party.txt`](licenses/MIT-third-party.txt) |

Upstream projects (pinned from assembly metadata inside `LibreHardwareMonitor.zip`):
[Aga.Controls](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/tree/v0.9.6/Aga.Controls),
[BlackSharp `c70b735c`](https://github.com/Blacktempel/BlackSharp/tree/c70b735c6cec123ee8a046ac4a0bc6c606f52cf0),
[DiskInfoToolkit `25319eae`](https://github.com/Blacktempel/DiskInfoToolkit/tree/25319eae5781e75bcf141e844ceab2afe94d40ea),
[RAMSPDToolkit `3b47b960`](https://github.com/Blacktempel/RAMSPDToolkit/tree/3b47b960e0830fef344624ad5e389675d5f0a1ce),
[HidSharp `2.6.4`](https://www.nuget.org/packages/HidSharp/2.6.4),
[OxyPlot `74d1600e`](https://github.com/oxyplot/oxyplot/tree/74d1600e66199bbf8630c79929e1d0fa46e4101d),
[TaskScheduler](https://github.com/dahall/TaskScheduler),
[.NET runtime](https://github.com/dotnet/runtime).

The archive also contains `.pdb` symbol files and localized resource folders for
`Microsoft.Win32.TaskScheduler`; these are part of the same unmodified upstream release
and its assemblies.

## Inside the PawnIO 2.2.0 payload

`PawnIO_setup.exe` is the official digitally signed installer for PawnIO 2.2.0 (product
version 2.2.0.0, Copyright © 2026 namazso `<admin@namazso.eu>`, published at
`namazso/PawnIO.Setup`). Airglow redistributes the official signed installer unmodified
under `PawnIO.Setup`'s binary redistribution permission. The PawnIO driver, PawnIOLib and
tooling source code are licensed under GPL-2.0-or-later with a special exception for
LGPL-compatible programs and independent modules that talk to PawnIO only through its
device I/O control interface. The full notice and exception, with the GPL v2 text, are in
[`licenses/PawnIO-GPL-2.0-with-exception.txt`](licenses/PawnIO-GPL-2.0-with-exception.txt).

- Upstream source (driver, PawnIOLib, tooling): <https://github.com/namazso/PawnIO/tree/2.2.0>
- Official signed installer release: <https://github.com/namazso/PawnIO.Setup/releases/tag/2.2.0>
- PawnIO modules source (LGPL-2.1): <https://github.com/namazso/PawnIO.Modules>

When Airglow's uninstaller runs, it removes the managed backend and the two sign-in
tasks but leaves the PawnIO driver installed by default, because other hardware tools can
share it. The setup helper can remove it on request with
`AirglowSetup.exe --uninstall --remove-pawnio`.

## Inside the OpenRGB 1.1 Windows archive

The base license of OpenRGB is GPL-2.0-or-later
([`licenses/GPL-2.0.txt`](licenses/GPL-2.0.txt)). The archive contains `OpenRGB.exe` plus
these separate runtime files:

| File(s) | Component | Version | License | License file / upstream |
| --- | --- | --- | --- | --- |
| `OpenRGB.exe` | OpenRGB | 1.1 (`8e16de2`) | GPL-2.0-or-later | [`GPL-2.0.txt`](licenses/GPL-2.0.txt); source at [tag `release_1.1`](https://github.com/CalcProgrammer1/OpenRGB/tree/release_1.1) ([commit `8e16de2`](https://github.com/CalcProgrammer1/OpenRGB/tree/8e16de2)) |
| `Qt6Core.dll`, `Qt6Core5Compat.dll`, `Qt6Gui.dll`, `Qt6OpenGL.dll`, `Qt6Widgets.dll`, `platforms/qwindows.dll`, `imageformats/qgif.dll`, `imageformats/qico.dll`, `imageformats/qjpeg.dll`, `styles/qmodernwindowsstyle.dll` | Qt 6.8.3 runtime (The Qt Company Ltd.) | 6.8.3 | LGPL-3.0 (Qt open-source edition) | [`LGPL-3.0.txt`](licenses/LGPL-3.0.txt) and [`GPL-3.0.txt`](licenses/GPL-3.0.txt); source: [qtbase `v6.8.3`](https://github.com/qt/qtbase/tree/v6.8.3), [qt5compat `v6.8.3`](https://github.com/qt/qt5compat/tree/v6.8.3); [Qt licensing](https://www.qt.io/licensing/) |
| `libusb-1.0.dll` | libusb | 1.0.27 | LGPL-2.1-or-later | [`LGPL-2.1.txt`](licenses/LGPL-2.1.txt); [libusb `v1.0.27`](https://github.com/libusb/libusb/tree/v1.0.27) |
| `hidapi-hotplug.dll` | hidapi | 0.15.0 | GPL-3.0, BSD-3-Clause or the original HIDAPI license (at the user's choice) | [`BSD-3-Clause-hidapi.txt`](licenses/BSD-3-Clause-hidapi.txt), [`GPL-3.0.txt`](licenses/GPL-3.0.txt); [hidapi `hidapi-0.15.0`](https://github.com/libusb/hidapi/tree/hidapi-0.15.0) |
| `PawnIOLib.dll` | PawnIOLib (from the PawnIO project) | bundled with OpenRGB 1.1 (`8e16de2`) | LGPL-2.1-or-later | [`LGPL-2.1.txt`](licenses/LGPL-2.1.txt); [PawnIO `2.2.0`, `PawnIOLib`](https://github.com/namazso/PawnIO/tree/2.2.0/PawnIOLib) |
| `LedsValve.bin`, `LpcIO.bin`, `SmbusI801.bin`, `SmbusIntelSkylakeIMC.bin`, `SmbusNCT6793.bin`, `SmbusPIIX4.bin` | PawnIO modules | bundled with OpenRGB 1.1 (`8e16de2`) | LGPL-2.1, compatible with the PawnIO exception | [`LGPL-2.1.txt`](licenses/LGPL-2.1.txt), [`PawnIO-GPL-2.0-with-exception.txt`](licenses/PawnIO-GPL-2.0-with-exception.txt); [PawnIO.Modules](https://github.com/namazso/PawnIO.Modules) (exact module builds packaged in OpenRGB `release_1.1` / `8e16de2`) |
| `dxcompiler.dll`, `dxil.dll` | Microsoft DirectX Shader Compiler runtime | 10.0.19041.5609 | `dxcompiler.dll`: UIUC/LLVM open-source terms; `dxil.dll`: Microsoft closed-source terms (Microsoft Corporation) | See "Microsoft components" below |

Notes:

- **Qt.** The Qt DLLs are loaded as separate files from the OpenRGB folder; they are not
  statically linked into `OpenRGB.exe`. Qt's image-format plugins can include Qt's own
  third-party components (such as image codecs); Qt ships their notices in the
  `LICENSES` directory of its source tree.
- **libusb and hidapi.** Both are separate DLLs in the OpenRGB folder. hidapi is offered
  under three licenses upstream; the BSD-3-Clause text is included here.
- **PawnIO modules.** These `.bin` files are the PawnIO modules OpenRGB loads through
  `PawnIOLib.dll`. Their sources are published in the PawnIO.Modules repository.
- **File versions.** The version strings above come from the Windows version resources
  of the files in the upstream archive (for example, `Qt6Core.dll` reports 6.8.3.0 and
  `libusb-1.0.dll` reports 1.0.27.11882).

### Other projects inside OpenRGB.exe

OpenRGB's README lists the projects it directly relies on; its source tree also vendors
other libraries under `dependencies/`. Many are compiled into `OpenRGB.exe`. OpenRGB's
GPL-2.0-or-later source at tag `release_1.1` (commit `8e16de2`) is the authoritative
source for the executable as a whole; the table records the individual projects and the
license information available from their upstream repositories. Entries marked "Per
upstream project" have no license file in OpenRGB's tree; check the linked project.

| Project | License | Where to find it |
| --- | --- | --- |
| libe131 | Apache-2.0 (Copyright 2016 Hugo Hromic) | [hhromic/libe131](https://github.com/hhromic/libe131); `dependencies/libe131/` |
| hueplusplus 1.2.0 | LGPL-3.0 | [enwi/hueplusplus](https://github.com/enwi/hueplusplus); `dependencies/hueplusplus-1.2.0/LICENSE` |
| cpp-httplib 0.16.0 | MIT (Copyright (c) 2024 Yuji Hirose) | [yhirose/cpp-httplib](https://github.com/yhirose/cpp-httplib); `dependencies/httplib/` |
| nlohmann/json 3.11.3 | MIT (Copyright (c) 2013-2023 Niels Lohmann) | [nlohmann/json](https://github.com/nlohmann/json); `dependencies/json/` |
| mbedTLS 3.2.1 | Apache-2.0 | [Mbed-TLS/mbedtls](https://github.com/Mbed-TLS/mbedtls); `dependencies/mbedtls-3.2.1/` |
| stb_image_write 1.16 | Public domain or MIT | [nothings/stb](https://github.com/nothings/stb); `dependencies/stb/` |
| mdns | Unlicense | [mjansson/mdns](https://github.com/mjansson/mdns); `dependencies/mdns/` |
| macUSPCIO | GPL-3.0 | [ShadyNawara/macUSPCIO](https://github.com/ShadyNawara/macUSPCIO); `dependencies/macUSPCIO/` |
| PawnIO | GPL-2.0-or-later with special exception; modules LGPL-2.1 | [namazso/PawnIO](https://github.com/namazso/PawnIO); `dependencies/PawnIO/` |
| NVFC | Per upstream project | [graphitemaster/NVFC](https://github.com/graphitemaster/NVFC); `dependencies/NVFC/` |
| Qt-Plus (ColorWheel) | Per upstream project | [liuyanghejerry/Qt-Plus](https://github.com/liuyanghejerry/Qt-Plus); `dependencies/ColorWheel/` |
| AMD ADL headers (`display-library`) | Per upstream project | [GPUOpen-LibrariesAndSDKs/display-library](https://github.com/GPUOpen-LibrariesAndSDKs/display-library); `dependencies/display-library/` |
| CRCpp (v1.2.0.0) | BSD-3-Clause (Copyright (c) 2022 Daniel Bahr) | `dependencies/CRCpp/CRC.h` in OpenRGB's source tree |

### Microsoft components

`dxcompiler.dll` and `dxil.dll` in the OpenRGB archive carry Microsoft Corporation
product and version metadata (10.0.19041.5609). `dxcompiler.dll` is built from
Microsoft's DirectX Shader Compiler open-source project
(<https://github.com/microsoft/DirectXShaderCompiler>, University of Illinois/NCSA Open
Source License), while `dxil.dll` is Microsoft's closed-source signed DXIL validator
binary. Both are included inside the unmodified upstream OpenRGB Windows archive; they
are not covered by OpenRGB's GPL-2.0-or-later license, and no Microsoft license text is
bundled in the OpenRGB archive.

## Airglow's own bundled third-party material

- **Inno Setup 6.7.3** (Inno Setup License, Copyright (C) 1997-2026 Jordan Russell /
  Portions Copyright (C) 2000-2026 Martijn Laan; <https://jrsoftware.org/isinfo.php>).
  Airglow's Windows installers (`Airglow-Setup-3.2.1-windows-x64.exe` and
  `Airglow-Setup-windows-x64.exe`) are compiled with unmodified Inno Setup 6.7.3,
  retaining Inno Setup's built-in copyright notices and references.
- **Geist and Geist Mono fonts** (SIL Open Font License 1.1, Copyright 2026 The Geist
  Project Authors). The font files and `OFL.txt` are in
  [`crates/airglow-ui/assets/fonts/`](crates/airglow-ui/assets/fonts/), and the fonts are
  embedded in Airglow's executable. The license text is also in
  [`licenses/OFL-1.1.txt`](licenses/OFL-1.1.txt). Source:
  <https://github.com/vercel/geist-font>.
- **Rust crates.** Both `Airglow.exe` and `AirglowSetup.exe` statically link the Rust
  crates pinned in [`Cargo.lock`](Cargo.lock). Those crates are not redistributed as
  separate binaries; their own licenses and copyright notices are declared by their
  upstream crate manifests (inspectable via `cargo metadata` in the workspace). Airglow's
  own code remains MIT licensed.

## Source availability and redistribution

Airglow distributes the backend payloads exactly as their upstream projects published
them. Because they are unmodified:

- **LibreHardwareMonitor 0.9.6** (MPL-2.0) — corresponding source is tag `v0.9.6` at
  <https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/tree/v0.9.6>. Its bundled
  MPL-2.0 libraries are pinned to:
  - BlackSharp.Core 1.0.7 — <https://github.com/Blacktempel/BlackSharp/tree/c70b735c6cec123ee8a046ac4a0bc6c606f52cf0>
  - DiskInfoToolkit 1.1.2 — <https://github.com/Blacktempel/DiskInfoToolkit/tree/25319eae5781e75bcf141e844ceab2afe94d40ea>
  - RAMSPDToolkit-NDD 1.4.2 — <https://github.com/Blacktempel/RAMSPDToolkit/tree/3b47b960e0830fef344624ad5e389675d5f0a1ce>
- **OpenRGB 1.1** (GPL-2.0-or-later) — corresponding source is tag `release_1.1` / commit
  `8e16de2` at <https://github.com/CalcProgrammer1/OpenRGB/tree/8e16de2> (also published
  at <https://codeberg.org/OpenRGB/OpenRGB/src/tag/release_1.1>). OpenRGB also credits
  the projects listed above; their sources are at the linked upstream repositories.
- **PawnIO 2.2.0** (GPL-2.0-or-later with special exception) — corresponding source for
  the driver, PawnIOLib and tooling is tag `2.2.0` at
  <https://github.com/namazso/PawnIO/tree/2.2.0>. The official signed installer is
  published at <https://github.com/namazso/PawnIO.Setup/releases/tag/2.2.0>. Source for
  the LGPL-2.1 PawnIO `.bin` modules bundled in OpenRGB 1.1 (`8e16de2`) is at
  <https://github.com/namazso/PawnIO.Modules>.
- **Qt 6.8.3** (LGPL-3.0) — source is published by The Qt Company at
  <https://github.com/qt> (including `qtbase` and `qt5compat` at tag `v6.8.3`). The Qt
  DLLs in the OpenRGB folder are separate, replaceable shared libraries.
- **libusb 1.0.27** (LGPL-2.1-or-later) — <https://github.com/libusb/libusb/tree/v1.0.27>.
- **hidapi 0.15.0** (BSD-3-Clause / GPL-3.0) — <https://github.com/libusb/hidapi/tree/hidapi-0.15.0>.

### Written offer for corresponding source code

In accordance with Section 3(b) of the GNU General Public License v2.0, Section 6(c) of
the GNU Lesser General Public License v2.1, Section 4(d) of the GNU Lesser General Public
License v3.0, and Section 3.2(a) of the Mozilla Public License v2.0, for any binary copy
of Airglow's full installer or helper pack that we distribute containing third-party
GPL-, LGPL-, or MPL-licensed components (including **OpenRGB 1.1** commit `8e16de2`,
**PawnIO 2.2.0**, the **PawnIO modules** bundled in OpenRGB 1.1, **libusb 1.0.27**,
**hidapi 0.15.0**, **Qt 6.8.3**, and **LibreHardwareMonitor 0.9.6** with its MPL-2.0
libraries):

> **Written offer (valid for at least three years):** For at least three (3) years from
> the date you received a copy of an Airglow full installer or helper pack (3.0.0 or
> later) from us, we offer to provide any third party, upon request and at no charge (or for no more
> than the reasonable cost of physically performing source distribution if physical media
> is requested), a complete machine-readable copy of the corresponding source code for
> every GPL-, LGPL-, and MPL-licensed component redistributed in that release, under the
> terms of each component's respective license.
>
> **How to request corresponding source:** Open a source-request issue at
> <https://github.com/Heavenlystorm/airglow/issues> referencing the Airglow release tag
> (for example `v3.2.1`) and the component(s) requested, and we will provide direct access
> to the exact corresponding source archive(s) matching the redistributed binaries.

If you redistribute Airglow's combined installer or the helper pack, keep `LICENSE`, this
notice and `licenses/` with it, keep the upstream payloads unmodified, and follow each
upstream project's terms (including maintaining corresponding-source compliance for the
GPL/LGPL/MPL components). The hashes above identify the exact upstream files. Release
checksums for Airglow's own assets are published in `SHA256SUMS.txt` on the release page;
the setup helper verifies the pinned payload hashes in `payload.lock.json` before
installing.

## Trademarks

OpenRGB, LibreHardwareMonitor, PawnIO, Qt, Windows, and any other product or company
names mentioned here are trademarks or registered trademarks of their respective owners.
Airglow is not affiliated with or endorsed by those projects or companies.
