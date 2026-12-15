# Bundled license texts

This folder holds the license texts for the third-party software that Airglow's
one-click install ships or redistributes. Component versions, upstream tags, SHA-256
hashes and source-availability notes are in [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md)
at the repository root. Airglow's own source code is MIT licensed; see [LICENSE](../LICENSE).

The texts were copied from the upstream projects at the tags listed below. Anything
outside a quoted licence text (a title, a source URL, a short note about where a
component ships) is explanatory and is not part of the licence.

| File | Applies to | Upstream text |
| --- | --- | --- |
| [MPL-2.0.txt](MPL-2.0.txt) | LibreHardwareMonitor 0.9.6, and the MPL-2.0 libraries bundled in its release archive (BlackSharp.Core, DiskInfoToolkit, RAMSPDToolkit-NDD) | `LibreHardwareMonitor` tag `v0.9.6`, `LICENSE` |
| [GPL-2.0.txt](GPL-2.0.txt) | OpenRGB 1.1 (`release_1.1`, commit `8e16de2`; GPL-2.0-or-later) | `OpenRGB` tag `release_1.1`, `LICENSE` |
| [PawnIO-GPL-2.0-with-exception.txt](PawnIO-GPL-2.0-with-exception.txt) | PawnIO 2.2.0 driver/library source (official signed `PawnIO_setup.exe` redistributed unmodified per `PawnIO.Setup`) and the PawnIO modules in the OpenRGB archive | `PawnIO` tag `2.2.0`, `README.md` and `COPYING` |
| [LGPL-3.0.txt](LGPL-3.0.txt) | Qt 6.8.3 runtime DLLs in the OpenRGB archive; hueplusplus 1.2.0 in OpenRGB.exe | `qtbase` tag `v6.8.3`, `LICENSES/LGPL-3.0-only.txt`; `OpenRGB` tag `release_1.1`, `dependencies/hueplusplus-1.2.0/LICENSE` |
| [GPL-3.0.txt](GPL-3.0.txt) | Referenced by `LGPL-3.0.txt`; macUSPCIO (in OpenRGB's dependency tree) | `qtbase` tag `v6.8.3`, `LICENSES/GPL-3.0-only.txt` |
| [LGPL-2.1.txt](LGPL-2.1.txt) | libusb 1.0.27 (`libusb-1.0.dll`); PawnIOLib (`PawnIOLib.dll`) and PawnIO modules in the OpenRGB archive | `libusb` tag `v1.0.27`, `COPYING` |
| [BSD-3-Clause-hidapi.txt](BSD-3-Clause-hidapi.txt) | hidapi 0.15.0 (`hidapi-hotplug.dll`) | `hidapi` tag `hidapi-0.15.0`, `LICENSE-bsd.txt` |
| [BSD-3-Clause-CRCpp.txt](BSD-3-Clause-CRCpp.txt) | CRCpp 1.2.0.0 (compiled into OpenRGB.exe) | `OpenRGB` tag `release_1.1`, `dependencies/CRCpp/CRC.h` |
| [BSD-2-Clause-Aga.Controls.txt](BSD-2-Clause-Aga.Controls.txt) | Aga.Controls (`Aga.Controls.dll`) in the LibreHardwareMonitor archive | `LibreHardwareMonitor` tag `v0.9.6`, `Aga.Controls/license.txt` |
| [Apache-2.0.txt](Apache-2.0.txt) | HidSharp 2.6.4 in the LibreHardwareMonitor archive; libe131 and mbedTLS 3.2.1 in OpenRGB.exe | <https://www.apache.org/licenses/LICENSE-2.0.txt> |
| [MIT-third-party.txt](MIT-third-party.txt) | OxyPlot 2.2.0, TaskScheduler 2.12.2 and the .NET runtime libraries in the LibreHardwareMonitor archive; cpp-httplib 0.16.0, nlohmann/json 3.11.3 and stb_image_write 1.16 in OpenRGB.exe | Upstream `LICENSE` files, collected in one place for convenience |
| [OFL-1.1.txt](OFL-1.1.txt) | Geist and Geist Mono fonts embedded in Airglow.exe | `crates/airglow-ui/assets/fonts/OFL.txt` (Copyright 2026 The Geist Project Authors) |

Some files are compilations rather than a single upstream file:

- `PawnIO-GPL-2.0-with-exception.txt` combines the licence notice and special exception
  from PawnIO's `README.md` with the GNU GPL v2 text from `COPYING`.
- `MIT-third-party.txt` collects several MIT notices, each with its own copyright line.
- `GPL-2.0.txt` is the text that OpenRGB and PawnIO both distribute; PawnIO's copy
  (`COPYING`) is included in `PawnIO-GPL-2.0-with-exception.txt`.

Not every component that ships inside an upstream archive has a standalone text here:

- `dxcompiler.dll` and `dxil.dll` in the OpenRGB archive are Microsoft components. See
  the "Microsoft components" note in [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md).
- The Microsoft Visual C++ Redistributable (`vc_redist.x64.exe`) is closed-source
  Microsoft software under Microsoft's own license terms, which the installer carries.
  See the bundled payloads table in [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md).
- OpenRGB's other vendored dependencies (NVFC, Qt-Plus ColorWheel, AMD display-library,
  mdns) keep their own upstream terms; see OpenRGB's `README.md` and its `dependencies/`
  folder at tag `release_1.1`.
