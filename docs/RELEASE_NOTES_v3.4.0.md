Airglow 3.4.0 for Windows 10 and 11 (x64)

[**Download the full Windows installer**](https://github.com/Heavenlystorm/airglow/releases/download/v3.4.0/Airglow-Setup-3.4.0-windows-x64.exe)

**If your NZXT fans surged on beta 1, update to 3.4.0.** This release includes the beta 2 fix for padded USB reports and adds protection when a sensor, fan hub or lighting service stops responding. You can keep your existing fan curves.

## Install or update

- **New to Airglow?** Open the installer and leave hardware setup selected. The app, hardware tools, driver and runtime are included. If asked, restart Windows, reopen Airglow and choose **Finish setup**.
- **Already using Airglow?** For a normal per-user installation, choose **Stable** and **Check for updates** in **Settings → Updates**. The Windows updater replaces the app only. If you run Airglow as administrator, use a protected folder or want to refresh older hardware tools offline, quit Airglow from the tray and run the full installer once.
- **Want to explore first?** Open **Airglow Preview** from Start to try a sample PC with hardware output disabled.

## Cooling and hardware

- Windows can pad a 64-byte command to a full USB report. Airglow accepts completed padded writes and still retries genuine short writes. A failing hub no longer forces healthy hubs through the same recovery cycle.
- Airglow checks for missing temperatures on multi-CPU and multi-GPU systems. When a temperature disappears, a lower queued fan target must wait for fresh readings. A returning RPM value alone cannot lower the fallback speed.
- On hybrid laptops, Airglow uses the integrated GPU temperature when the dedicated GPU has no live reading. Either GPU can trigger emergency cooling. Thermal limits and remaining headroom no longer count as core temperatures.
- Auto-Tune stops if a controller rejects speed changes, the connected hubs change or a monitored fan stalls during a pause. A fan that has restarted stays at or above its measured restart speed while the other fans finish their tests. Bulk curve assignment skips pumps and ambiguous headers.
- Fan assignments follow the sensor server. In-app repair waits for confirmation that controlled motherboard fans have returned to Auto. Setup keeps existing OpenRGB services and protects previous sensor settings during repair.
- In-place updates run as your normal Windows user and wait for hardware setup to finish before restarting. For protected app folders, quit Airglow and use the full installer.
- Arrange lighting across 17 PC and desk layouts, including small cases, laptops, handhelds and open benches. Move or rotate zones in **Lighting → Arrange**. Airglow uses device identifiers where available to keep assignments through reconnects.

Hardware support depends on what the controller and firmware expose. Keep a working firmware cooling profile and check live readings on your PC. This release is unsigned. The [Windows checksums](https://github.com/Heavenlystorm/airglow/releases/download/v3.4.0/SHA256SUMS.txt) and GitHub build attestations cover the downloads.

[Windows installation guide](https://github.com/Heavenlystorm/airglow/blob/v3.4.0/docs/FULL_INSTALL.md) · [Linux installers](https://github.com/Heavenlystorm/airglow/releases/tag/linux-v3.4.0)
