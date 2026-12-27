Airglow 3.5.0 for Linux (x86-64)

| Desktop | Full installer |
| --- | --- |
| Ubuntu 22.04 and Debian 12 | [**Download .deb**](https://github.com/Heavenlystorm/airglow/releases/download/linux-v3.5.0/Airglow-Setup-3.5.0-linux-x86_64.deb) |
| Fedora 44 | [**Download .rpm**](https://github.com/Heavenlystorm/airglow/releases/download/linux-v3.5.0/Airglow-Setup-3.5.0-linux-x86_64.rpm) |

Quit Airglow and open the package for your desktop. If you already use Airglow, choose the same package type. Each installer includes the runtime libraries, the OpenRGB bridge and the USB access rules. Motherboard fan speeds remain read-only.

Try **Airglow Preview → Devices → Try LED setup** to explore the editor with a sample PC and hardware output off.

## Set up the lights connected to a controller

- Open **Devices → Set up LEDs**. Empty channels stay visible. Choose one of 81 fan and strip profiles or enter a custom count. Three 12-position fans in series use 36 addresses. A mirrored splitter repeats the same 12.
- For a verified bundled service, you can review a count change on selected Lighting Node Pro, Lighting Node Core, Razer Chroma Addressable RGB and original Nollie 8 or 16 outputs. Airglow reads back the count. Recheck after a restart.
- Run a six-second light check to see the first position, direction and the last position. Review the wiring before saving the local layout. The [channel guide](https://github.com/Heavenlystorm/airglow/blob/linux-v3.5.0/docs/LIGHTING_CHANNELS.md) covers missing outputs and recovery.

## Readings and reports

- **Devices** can show Kraken X3 pump RPM and coolant temperature from existing kernel sensor readings. This adds no pump controls.
- **Devices → Hardware report** lets you select devices, record results or requests, and inspect the exact text before copying it. Nothing is uploaded automatically. [How to report a result](https://github.com/Heavenlystorm/airglow/blob/linux-v3.5.0/docs/HARDWARE_TESTS.md)

## Before testing on your PC

We tested the controller operations in software. All 34 checks in the [physical pilot](https://github.com/Heavenlystorm/airglow/blob/linux-v3.5.0/hardware/pilot/pilot-matrix.csv) still need owners to try them on real hardware. A component profile describes its lighting positions. Check the controller, connector, wiring and limits separately. Keep your existing cooling setup in place.

On the five controller models above, Airglow pauses the whole lighting update while any active output is missing from the layout. The last color can remain visible, including when turning lights off. Restore or add each nonzero output to resume.

These downloads are unsigned. [Linux checksums](https://github.com/Heavenlystorm/airglow/releases/download/linux-v3.5.0/SHA256SUMS) · [Linux installation guide](https://github.com/Heavenlystorm/airglow/blob/linux-v3.5.0/docs/LINUX.md) · [Linux sources](https://github.com/Heavenlystorm/airglow/releases/download/linux-v3.5.0/Airglow-3.5.0-linux-sources.tar.gz) · [Windows release](https://github.com/Heavenlystorm/airglow/releases/tag/v3.5.0)
