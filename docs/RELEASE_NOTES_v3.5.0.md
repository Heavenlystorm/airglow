Airglow 3.5.0 for Windows 10 and 11 (x64)

[**Download the full Windows installer**](https://github.com/Heavenlystorm/airglow/releases/download/v3.5.0/Airglow-Setup-3.5.0-windows-x64.exe)

Quit Airglow from the tray before running the installer. The in-app updater replaces the app alone. If you use the bundled lighting service and Airglow cannot verify its profile, use the matching full installer with hardware setup enabled. Owners of a separate OpenRGB server can keep using its own zone editor.

Try **Airglow Preview → Devices → Try LED setup** to explore the editor with a sample PC and hardware output off.

## Set up the lights connected to a controller

- Open **Devices → Set up LEDs**. Empty channels stay visible. Choose one of 81 fan and strip profiles or enter a custom count. Three 12-position fans in series use 36 addresses. A mirrored splitter repeats the same 12.
- For a verified bundled service, you can review a count change on selected Lighting Node Pro, Lighting Node Core, Razer Chroma Addressable RGB and original Nollie 8 or 16 outputs. Airglow reads back the count. Recheck after a restart.
- Run a six-second light check to see the first position, direction and the last position. Review the wiring before saving the local layout. The [channel guide](https://github.com/Heavenlystorm/airglow/blob/v3.5.0/docs/LIGHTING_CHANNELS.md) covers missing outputs and recovery.

## Readings and reports

- **Devices** can show Kraken X3 pump RPM and coolant temperature from an existing local LibreHardwareMonitor service. This adds no pump controls.
- **Devices → Hardware report** lets you select devices, record results or requests, and inspect the exact text before copying it. Nothing is uploaded automatically. [How to report a result](https://github.com/Heavenlystorm/airglow/blob/v3.5.0/docs/HARDWARE_TESTS.md)

## Before testing on your PC

We tested the controller operations in software. All 34 checks in the [physical pilot](https://github.com/Heavenlystorm/airglow/blob/v3.5.0/hardware/pilot/pilot-matrix.csv) still need owners to try them on real hardware. A component profile describes its lighting positions. Check the controller, connector, wiring and limits separately. Keep your existing cooling setup in place.

On the five controller models above, Airglow pauses the whole lighting update while any active output is missing from the layout. The last color can remain visible, including when turning lights off. Restore or add each nonzero output to resume.

These downloads are unsigned. [Windows checksums](https://github.com/Heavenlystorm/airglow/releases/download/v3.5.0/SHA256SUMS.txt) · [Windows installation guide](https://github.com/Heavenlystorm/airglow/blob/v3.5.0/docs/FULL_INSTALL.md) · [Linux release](https://github.com/Heavenlystorm/airglow/releases/tag/linux-v3.5.0)
