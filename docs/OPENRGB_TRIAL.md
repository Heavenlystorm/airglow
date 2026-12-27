# OpenRGB detector trial

**Keep the packaged OpenRGB revision unchanged.** The candidate recognizes the three target identifiers, but its Linux output drops two existing access rules and its NZXT Control Hub table disagrees with the native driver. Current Linux permissions omit all three new IDs. No controller was opened, no color was sent, and no cooling or LCD function was tested.

## Results

The offline tool builds three C++17 probes. The first two use the [packaged upstream revision](https://github.com/CalcProgrammer1/OpenRGB/tree/8e16de27858cf2be6af54a33ce003df74cb9fd3e) and a [later candidate](https://github.com/CalcProgrammer1/OpenRGB/tree/be4e3c0f38e12f425b4c9a89775046df6ddb4f0f). The third applies the isolated exclusions described below to the candidate.

| Probe | HID registrations compiled | Synthetic descriptors | Result |
| --- | ---: | ---: | --- |
| Upstream 1.1 | 64 | 448 | The three new pairs are absent. Existing K70 RGB PRO and Kraken X3 entries provide controls. |
| Candidate | 78 | 546 | All 64 baseline label, ID and filter signatures remain. The three new pairs have matching data tables. |
| Selective candidate | 114 | 798 | Only the two K70 PRO MINI variants and Kraken Plus are eligible among the 40 new explicit HID pairs. The other 37 and both held IDs are excluded. |

The probe compiles the original registration macros, static constructors, registration functions, HID matching methods and device data tables from the supplied archives. It replaces discovery callbacks with functions that abort if called. Each registration receives a matching synthetic HID descriptor and six variations that change the vendor, product, interface, usage page, usage or bus one at a time. The comparison must reject mismatches for constrained fields and accept changes to wildcard fields. The selective build additionally compiles the upstream per-name detector settings check against an in-memory fixture.

| Candidate | Compiled observation | What still needs a physical test |
| --- | --- | --- |
| [K70 PRO MINI WIRELESS Black](https://github.com/CalcProgrammer1/OpenRGB/blob/be4e3c0f38e12f425b4c9a89775046df6ddb4f0f/Controllers/CorsairPeripheralV2Controller/CorsairPeripheralV2Devices.cpp#L1238-L1250) `1B1C:1BB6` | Interface 1, usage page `FF42`, 5 × 14 layout, 1,025-byte packet field | Confirm wired and receiver identities separately, key order, live color, wake and reconnect. |
| [K70 PRO MINI WIRELESS White](https://github.com/CalcProgrammer1/OpenRGB/blob/be4e3c0f38e12f425b4c9a89775046df6ddb4f0f/Controllers/CorsairPeripheralV2Controller/CorsairPeripheralV2Devices.cpp#L1252-L1264) `1B1C:1BD3` | Same filters and matrix dimensions | Repeat the checks on this exact variant. Matrix dimensions alone cannot establish LED count or transport compatibility. |
| [NZXT Kraken 2024 Plus](https://github.com/CalcProgrammer1/OpenRGB/blob/be4e3c0f38e12f425b4c9a89775046df6ddb4f0f/Controllers/NZXTHue2Controller/NZXTHue2Devices.cpp#L260-L275) `1E71:3014` | The VID/PID filter has no interface constraint. The table specifies a 512-byte protocol, one RGB zone named “Fans” and zero fan channels. | Confirm exact model, lighting zone and device ownership. Keep cooling under its existing owner. The LCD remains unverified. |

### Sample overlap

The frozen sample contains 840 distinct USB pairs. Its comparison with 1,189 exact access rules from the Airglow 3.4.1 Debian package leaves 299 pairs outside that permission list. The static scan finds 1,145 explicit HID pairs at the baseline and 1,185 in the candidate. None of the 1,145 pairs disappears. **12 of those 299** acquire a candidate registration. The table lists those 12, grouped by the next step.

| Disposition | USB pairs | Reason |
| --- | --- | --- |
| Include in this isolated trial | `1B1C:1BB6`, `1B1C:1BD3`, `1E71:3014` | K70 PRO MINI variants and Kraken Plus |
| Resolve identity first | `0B05:186E`, `0B05:1ACE`, `320F:5055` | Display names differ across catalogs for 186E, the Omni receiver can represent other products, and two keyboard entries share 5055. |
| Separate candidates | `0B05:19D0`, `1532:0F28`, `18B5:0070`, `1B1C:0A17`, `1B1C:1BD4`, `2516:016D` | ASUS Scope NX TKL, Razer Raptor, Klipsch Lumina, Corsair Void, K70 PRO OPX and Cooler Master CK721. Klipsch registers two paths for one pair. Its ordinary HID callback returns an empty result, and the wrapped path filters interface 4. |

The two held IDs already register in both snapshots. The [Lian Li UNI Hub SL Infinity](https://openrgb.org/devices_1.1.html?search=Lian%20Li%20Uni%20Hub) `0CF2:A102` still needs model-specific evidence of stable live updates. The Witmod detector for `0416:C345` filters interface 2. Eighteen keyboard entries share that USB pair in the sample. One test cannot establish which firmware, edition or connection is present on a different keyboard.

These counts cover one-line, enabled-by-declaration, exact HID and wrapped HID registrations. Wildcards, disabled declarations, custom macros, serial, network and PCI registrations are outside this count. The static scan does not execute build-time platform conditions. Only the compiled selection receives descriptor checks. The approval status of a device, live Direct mode, safe channel ownership, performance, suspend and reconnect all require separate evidence.

### Linux access regression

Both full Qt builds linked successfully and passed the three static CLI checks below. The baseline build reproduced the exact published USB set after the installer filter ran. The baseline has the unmodified upstream detector names. The candidate has the three reviewed hybrid labels.

| Input to the installer filter | Exact pairs after including native | Difference from Airglow 3.4.1 |
| --- | ---: | --- |
| Full Qt baseline | 1,189 | Identical set |
| Full Qt candidate | 1,227 | 40 new, two missing |
| Candidate with only three additions retained | 1,190 | Three new, the same two missing |
| Same three additions plus the two previous HYTE lines | 1,192 | Three new and all 1,189 existing pairs retained |

The full Qt candidate emitted **1,226 distinct exact USB pairs**. Airglow’s unchanged `usb_rules` function in `installer/linux/build.py` accepted those pairs, excluded 26 other rule lines and added the native-only `0B05:1876`. The resulting set contains 1,227 pairs. All 40 additions from the declaration scan appear, including the same 12 sample matches. Two removals lie outside that scan.

The [previous custom rules](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/HYTENexusController/HYTENexusControllerDetect.cpp#L59-L60) cover the HYTE THICC Q60 `3402:0400` and Nexus Portal NP50 `3402:0901`. The [candidate's serial registrations](https://github.com/CalcProgrammer1/OpenRGB/blob/be4e3c0f38e12f425b4c9a89775046df6ddb4f0f/Controllers/HYTENexusController/HYTENexusControllerDetect.cpp#L29-L30) no longer print those lines. This is a change in generated permissions. The old rules never proved serial-port access or working lighting on either model.

Disabling a detector in settings does not filter the access list. The separate permission trial keeps only the three targeted additions, carries forward the exact HYTE lines printed by the baseline and checks both generated access lines per USB pair in memory. Keeping previous USB matches cannot fix a serial transport. Review both HYTE paths separately before any change. Never apply the raw upstream output to the host. It also contains requests for raw I²C, port access and unrelated device classes.

## Keep the shipping build isolated

A registration-only backport would omit the K70 layouts and the Kraken Plus protocol. The trial uses the candidate’s own device tables instead. `ownership.py` checks the candidate detector source digest and changes only the names of three registrations in an isolated copy. The shipping Linux patch is pinned to a different source digest and callback. It must keep rejecting this candidate.

| Revision | Trial lighting path | Fan path |
| --- | --- | --- |
| `1E71:2011`, `1E71:2019`, `1E71:201F` | The renamed six-channel detector remains eligible. | Airglow native, three ports |
| `1E71:2020` | Airglow native, six channels | Airglow native, three ports |
| `1E71:2022` | Airglow native, five channels | Airglow native, five ports |

The [candidate’s table for 2022](https://github.com/CalcProgrammer1/OpenRGB/blob/be4e3c0f38e12f425b4c9a89775046df6ddb4f0f/Controllers/NZXTHue2Controller/NZXTHue2Devices.cpp#L396-L412) declares six RGB and three fan channels. That disagrees with the native five-and-five profile. Keep the 2024 detector excluded. The selective probe applies Airglow’s seven native detector names after the split and verifies 19 native lighting exclusions. Aura `0B05:1876` has no explicit matching HID declaration in the scan.

The fixture also disables unrelated additions and the two holds. A collision with an existing detector name fails the trial. The in-memory fixture covers the selected explicit registrations. It does not configure a running service or prevent generic fallback paths elsewhere in OpenRGB. No permissions, drivers, startup tasks, managed profile, release pins or update channels change. Before considering a backend replacement, test the full target builds, single-writer behavior, cold start and rollback on isolated Windows and Linux test systems. Keep the existing backend until those checks pass.

## Reproduce the registration checks

Use Python 3.10+ and a C++17 compiler. The recorded runs used MSVC 14.44 in an x64 Visual Studio developer shell and GCC 15.2 on Linux. Both produced identical reports after normalizing line endings, with 1,792 synthetic descriptors checked per platform. For a driver-only check, download the [baseline](https://codeload.github.com/CalcProgrammer1/OpenRGB/tar.gz/8e16de27858cf2be6af54a33ce003df74cb9fd3e) and [candidate](https://codeload.github.com/CalcProgrammer1/OpenRGB/tar.gz/be4e3c0f38e12f425b4c9a89775046df6ddb4f0f) source archives and use the exact filenames below. Keep the original compressed bytes. The tool checks their SHA-256 digests before compiling. This mode exercises the pilot, held devices, hybrid ownership, retained filters and selective build. It leaves comparison metrics unknown.

The last two files are only needed to repeat the separate historical directory sample. They are frozen research inputs outside the app repository. If you have those exact exports, preserve their original bytes including line endings and omit `--drivers-only` from both comparison commands.

| File | Expected SHA-256 |
| --- | --- |
| `openrgb-8e16de2.tar.gz` | `92839b6703e2ff1355adb374dfc92666489fcbe3ac2ed721fa6f0ef1e44845c1` |
| `openrgb-be4e3c0.tar.gz` | `8e2edcb249a02163ddc663356c7ef727c106239bfbaef46938b100e57c9d99bb` |
| `usb-overlap.csv` | `1ec192969f410017c8f605e1c8e9b892e51287c48352ff01f848a269d389a026` |
| `linux-usb-ids.txt` | `d54012b9e0c3d281b7f7f75fb2f2f489d022a321e5cc7217a8515a8f39d83137` |

From the Airglow workspace root, point the two paths at the archive directory and a separate output directory outside the repository.

```powershell
$env:AIRGLOW_NO_HARDWARE = "1"
$data = "../openrgb-archives"
$out = "../airglow-driver-review"
python -B tools/openrgb-trial/trial.py --drivers-only --data $data --out $out
```

The program verifies archive hashes and revision roots, checks the Windows payload lock and Linux bridge references, builds temporary executables with no hardware library, then writes `openrgb-drivers.json` or, with the historical sample, `openrgb-trial.json`. It records the registration filters, source locations, hold decisions, counts, table fields, detector settings and native ownership comparison. Temporary code and executables are removed. A descriptor field of `-1` means unrestricted. Each probe must pass before the report is written.

## Reproduce the isolated Qt build

Use a separate, unprivileged Linux build environment with no USB bus exposed, no running SDK server and no access to the owner’s profiles. Prepare Python 3.12+, Make, CMake, a C++17 compiler, Qt 6 development tools and qmake6, pkg-config, libusb, libudev, I²C headers and the build dependencies listed in `installer/linux/build-deps.sh`. Provide a clean local hidapi-hotplug checkout at the pinned revision. Set `WORK`, `FROZEN_DATA` and `HIDAPI_SRC` to absolute paths. Use a fresh private workspace outside Airglow. The following commands require no network access and keep all output under that workspace.

```bash
set -eu
export AIRGLOW_NO_HARDWARE=1
HIDAPI_PREFIX="$WORK/hidapi-prefix"
TRIAL_ROOT="$WORK/source"
test "$(git -C "$HIDAPI_SRC" rev-parse HEAD)" = 238df449ecc0a56a70a3c8f4ebf46bb46857af27
test -z "$(git -C "$HIDAPI_SRC" status --porcelain)"
cmake -S "$HIDAPI_SRC" -B "$WORK/hidapi-build" -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="$HIDAPI_PREFIX" -DHIDAPI_BUILD_HIDTEST=OFF
cmake --build "$WORK/hidapi-build" --parallel 2
cmake --install "$WORK/hidapi-build"
export PKG_CONFIG_PATH="$HIDAPI_PREFIX/lib/pkgconfig:$HIDAPI_PREFIX/lib/x86_64-linux-gnu/pkgconfig"
pkg-config --exists hidapi-hotplug-hidraw libusb-1.0
python3 -B tools/openrgb-trial/stage.py --data "$FROZEN_DATA" --out "$TRIAL_ROOT"
for variant in stable candidate
do
    mkdir "$TRIAL_ROOT/$variant-build"
    (
        cd "$TRIAL_ROOT/$variant-build"
        qmake6 "../$variant/OpenRGB.pro" CONFIG+=release PREFIX=/usr
        make -j2 openrgb
        sha256sum openrgb
        readelf -d openrgb
    )
done
```

`stage.py` validates the archive digests before extraction. It leaves the stable tree intact. It changes only three display names in the candidate’s NZXT detection source, checking the modified digest against `58a658620d0fe579ea9c6687e0e81a8c65ef71108118c881881c25a04bf21420`. Its separate `detector-fixture.json` is the input used by the selective probe. The builds above do **not** embed this fixture. Do not copy the fixture to a live configuration, launch a bridge or install rules as part of this comparison. `AIRGLOW_NO_HARDWARE` applies to Airglow. It cannot isolate an upstream OpenRGB binary.

### Check the linked application without probing hardware

The recorded environment was Ubuntu 26.04.1 x86-64 on WSL2 with GCC 15.2, Qt 6.10.2, CMake 4.2.3 and hidapi-hotplug 0.15.0. The private development tools came from 127 Ubuntu packages verified against the package index's SHA-512 digests and extracted without system installation. A read-only overlay exposed those tools inside private mount, PID and network namespaces. The build used an unprivileged user, two cores and nice level 12. The release builder uses Ubuntu 22.04. This check cannot establish compatibility with the packaged runtime.

The archives have no `.git` metadata. Qmake prints missing-repository diagnostics and embeds blank Git fields. Use the archived source hashes to identify the revisions. Build timestamps will change the ELF hashes.

The baseline linked 1,091 object files and the candidate linked 1,143. GCC emitted 25 and 30 upstream warnings respectively. Both builds reported an uninitialized field in the Sinowealth detector. The candidate also reported an unused local variable in the Corsair V2 lighting path. These warnings remain for upstream review. The static checks do not exercise either controller’s output.

Only run the next step in an already isolated x86-64 Linux environment. It requires a compiler, Bubblewrap (tested with 0.11.1), libseccomp and permission to create user namespaces. Keep the network disconnected, expose only loopback, and mask `/sys`, hardware devices, host profiles and host file shares. The checker refuses a normal desktop environment. If the sandbox is unavailable, stop at the build and copy no rules.

`inspect_linux.py` checks the startup, CLI and detection sources and the Makefile paths. A small test program first verifies that no hardware nodes are exposed and that socket and device-control calls are denied. A fresh, read-only Bubblewrap sandbox with a seccomp allowlist then captures each of `--version`, `--help` and `--print-udev-rules` with `--nodetect --noautoconnect`. Each command [exits in the CLI parser](https://github.com/CalcProgrammer1/OpenRGB/blob/be4e3c0f38e12f425b4c9a89775046df6ddb4f0f/cli.cpp#L1788-L1840) before [resource initialization](https://github.com/CalcProgrammer1/OpenRGB/blob/be4e3c0f38e12f425b4c9a89775046df6ddb4f0f/startup/main_FreeBSD_Linux_MacOS.cpp#L78-L92).

```bash
for variant in stable candidate
do
    python3 -B tools/openrgb-trial/inspect_linux.py "$variant" \
      --source "$TRIAL_ROOT/$variant" --build "$TRIAL_ROOT/$variant-build" \
      --prefix "$HIDAPI_PREFIX" --out "$WORK/$variant-capture"
done
```

The final checks run offline on the saved text. They use the actual Linux packager's Python module, which imports Pillow. They never invoke the packager's main function, write an installable rule file or start the application.

```bash
python3 -B -m unittest discover -s tools/openrgb-trial -p 'test_*.py'
python3 -B tools/openrgb-trial/linux_rules.py --drivers-only --data "$FROZEN_DATA" \
    --baseline "$WORK/stable-capture/print-udev-rules.txt" \
    --candidate "$WORK/candidate-capture/print-udev-rules.txt" --out "$WORK"
```

The capture directory for each build contains the three text outputs and their hashes in `capture.json`. The driver-only comparison reconstructs the original access list from the stable capture, verifies its digest against Airglow 3.4.1 and writes `linux-drivers.json`. A changed or missing baseline fails this check. The separate historical comparison writes `linux-trial.json`. An unexpected ID, name or installer filter result fails the comparison. A successful comparison still records the outstanding release blockers.

OpenRGB’s detector and table sources carry GPL notices. Keep upstream source, the generated fragments and binaries in the separate build directory. Preserve the upstream license, source revision, change description and corresponding source for any distribution review. Airglow’s application and installer contain no trial binaries or modified upstream sources.
