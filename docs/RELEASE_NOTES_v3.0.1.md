# Airglow 3.0.1

3.0.1 fixes the gaps we found in the 3.0.0 one-click install. Use the same installer or the same Repair full install button as before.

## OpenRGB needs the Visual C++ runtime, and setup now installs it

The 3.0.0 notes said no Visual C++ Redistributable was needed. That was wrong. OpenRGB 1.1 is built with Microsoft's compiler and needs the Visual C++ runtime 14.44 or newer. On a PC without it, OpenRGB never started and Windows showed "MSVCP140.dll was not found" at every sign-in.

- Setup now checks the runtime DLLs in System32 and, when they are missing or too old, runs Microsoft's official signed `vc_redist.x64.exe` (14.52.37025) silently. The file is pinned by SHA-256 like the other payloads.
- It only runs when OpenRGB is selected and the runtime is actually missing, so most PCs never see it.
- If the runtime can't be installed, for example because another installer is busy, setup leaves OpenRGB off instead of registering a task that fails at every sign-in. Sensors and fan control carry on as normal. Click Repair full install to try again.
- If the runtime asks for a restart, setup says so and exits with code 3010, the same way it does for PawnIO.

## Only one LibreHardwareMonitor and one OpenRGB after a restart

3.0.0 stopped running copies of LibreHardwareMonitor and OpenRGB but left their own autostart entries alone. After the next restart both copies started and fought over ports 8085 and 6742 and the same hardware.

- Setup now finds other copies that start with Windows and turns those entries off. That covers LibreHardwareMonitor's own "Run on Windows startup" task, OpenRGB's "Start at login" shortcut, Run registry entries, and the `Airglow - OpenRGB` task from Airglow 1.x.
- Nothing is deleted. Tasks are disabled in Task Scheduler and the other entries are switched off the way Task Manager's Startup apps page does it, so you can turn any of them back on yourself.
- Each entry is listed on the finish page and in the Full install card, and recorded in `backend.json`. Uninstalling Airglow turns them all back on, unless you changed one yourself in the meantime.
- `AirglowSetup.exe --install --no-stop-existing` leaves your own copies alone if you want that.

## Installer

- The wizard skips the Welcome, folder and Tasks pages (going straight to Install), enables starting Airglow at sign-in by default on fresh installs (toggleable in Settings → General), and launches Airglow automatically when setup finishes cleanly.
- The finish page only says sensors, fan control and OpenRGB are running when setup had nothing to report. Otherwise it lists the notes, such as an entry it turned off or a backend that did not start.
- The restart message on the finish page and in the app no longer blames PawnIO when the Visual C++ runtime asked for the restart.
- On the Fans page, detected motherboard fan headers show a one-click **Enable Airglow curve** banner while leaving AIO pumps safely on BIOS Auto.
- Installing over Airglow 1.x removes the old "Airglow 1.x" entry from Installed apps and the old app's start-with-Windows entry, since both only pointed at the old copy. The 1.x files in `%LOCALAPPDATA%\Airglow` stay where they are.
- Every installer build is now installed, checked and uninstalled on a clean Windows runner before a release is published, and GitHub Actions attaches build provenance attestations (`gh attestation verify <file> --owner Heavenlystorm`) to every release asset.

## Upgrading from 3.0.0

- Run the 3.0.1 installer, or let the in-app updater update Airglow and then click Update backend under Settings → Sensors and devices → Full install.
- The helper pack is about 50 MB now because it carries the Visual C++ runtime installer.
- Windows 10 (1809 or newer) or Windows 11, 64-bit, as before.
- Airglow is still unsigned, so SmartScreen may warn. Check the SHA-256 against `SHA256SUMS.txt` before running.

## Downloads

- `Airglow-Setup-windows-x64.exe` (also published as `Airglow-Setup-3.0.1-windows-x64.exe`): recommended full installer with Airglow, LibreHardwareMonitor 0.9.6, PawnIO 2.2.0, OpenRGB 1.1 and the Visual C++ runtime installer.
- `Airglow.exe`: standalone portable executable.
- `Airglow-Helper-windows-x64.zip`: helper pack used by portable Airglow's in-app setup, and for manual or offline setup.
- `Airglow-3.0.1-windows-x64-portable.zip`: portable archive with `Airglow.exe`, `airglow.ico`, `README.md`, `LICENSE`, the full install guide, the third-party notices and `licenses/`.
- `SHA256SUMS.txt`: SHA-256 checksums.

---

[airglowrgb.com](https://airglowrgb.com/) · [Download and install guide](https://airglowrgb.com/download/) · [Full install guide](https://github.com/Heavenlystorm/airglow/blob/v3.0.1/docs/FULL_INSTALL.md) · [Third-party notices](https://github.com/Heavenlystorm/airglow/blob/v3.0.1/THIRD_PARTY_NOTICES.md) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
