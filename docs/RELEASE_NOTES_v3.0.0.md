# Airglow 3.0.0

3.0.0 turns Airglow into a one-click install. A new full installer sets up Airglow together with the sensor, fan and lighting backends that used to be manual steps — LibreHardwareMonitor, PawnIO and OpenRGB — and portable copies get the same setup from inside the app.

## One-click full install

- **New recommended download: `Airglow-Setup-windows-x64.exe` (also published as `Airglow-Setup-3.0.0-windows-x64.exe`).** It installs Airglow per user in `%LOCALAPPDATA%\Programs\Airglow` with a Start Menu folder (Airglow, Full install guide, Uninstall Airglow), then asks for administrator rights once (UAC) to set up the managed backend. If you decline the UAC prompt, Airglow is still installed and the finish page tells you to use **Install everything** or **Repair full install** in the app later.
- **Bundled backends, unmodified upstream releases.** LibreHardwareMonitor 0.9.6 (MPL-2.0), PawnIO 2.2.0 (GPL-2.0-or-later with the PawnIO special exception; official signed `PawnIO_setup.exe` redistributed unmodified) and OpenRGB 1.1 (GPL-2.0-or-later; its Windows archive also bundles Qt 6.8.3 under LGPL-3.0 and other upstream components). The setup helper verifies each payload's SHA-256 against the pinned hashes before installing anything.
- **No more manual backend setup.** No running LibreHardwareMonitor as Administrator by hand, no toggling its Remote Web Server, and no starting OpenRGB's SDK server yourself. Setup configures LibreHardwareMonitor's loopback web server (`127.0.0.1:8085`, starts minimized to the tray) and starts OpenRGB headless on `127.0.0.1:6742` with `--noautoconnect`.
- **One UAC prompt.** The app stays per user; the single elevation covers the PawnIO driver (installed silently, skipped when 2.2.0 or newer is already present), unpacking the backend into `%ProgramFiles%\Airglow\Backend`, and registering the sign-in tasks.
- **Setup checks its own work.** It waits for both loopback servers and reports whether LibreHardwareMonitor and OpenRGB came up. If one is still starting, Airglow keeps retrying and the setup log records a warning.

## Sign-in tasks, autostart and uninstall

- **Two sign-in tasks.** Setup registers `Airglow Sensors` (LibreHardwareMonitor, 5 seconds after sign-in) and `Airglow OpenRGB` (headless OpenRGB SDK server, 8 seconds after sign-in) for the installing account, with the highest available privileges, no execution time limit and a restart on failure.
- **Start with Windows.** The installer's **Start Airglow when I sign in** task is ticked by default; the same switch is under **Settings → General → Launch Airglow automatically with Windows**. A desktop shortcut is optional and off by default.
- **A real uninstaller.** It stops Airglow and the backends, then removes the app, Start Menu folder, any desktop shortcut, the start-with-Windows entry, both sign-in tasks and `%ProgramFiles%\Airglow\Backend`. If UAC is declined during uninstall, it lets you retry or cancels cleanly without stranding the backend. PawnIO is left installed by default because other hardware tools can share it; pass `/REMOVEPAWNIO` to the uninstaller (or `--remove-pawnio` to the helper) to remove it on request. Your settings in `%APPDATA%\Airglow-rs` are kept.
- **Reboot only when PawnIO asks for it.** On some systems PawnIO needs a restart before it is active. Setup still finishes successfully, records `reboot_required`, says "Restart Windows to finish activating PawnIO." and exits with code `3010`.

## One-click setup for portable copies

- **Install everything, Repair full install, Update backend.** **Settings → Sensors and devices** → **Full install** can install the same managed backend with one click, with no installer needed. The button follows the state: **Install everything** when no backend is installed, **Repair full install** when a backend install or manifest exists, and **Update backend** when the installed helper is older than the app. On the **Fans** page the same action appears as **Set up automatically** when LibreHardwareMonitor is not connected.
- **Helper pack.** Portable Airglow downloads `Airglow-Helper-windows-x64.zip` (a fixed name, about 32 MB) and `SHA256SUMS.txt` for its own release, falling back to the latest release, verifies the zip's SHA-256, and unpacks it under `%LOCALAPPDATA%\Airglow\helper-pack\extracted`. The download is cached in `%LOCALAPPDATA%\Airglow\setup-cache\`.
- **Same backend, same result.** One UAC prompt runs the same helper, which installs the same driver, managed backend, sign-in tasks and logs as the installer.
- **Offline or manual.** Download the same helper pack and run `AirglowSetup.exe --install` from an elevated prompt; `--dry-run --no-elevate --backend-dir "$env:TEMP\airglow-dry-run"` verifies and extracts payloads into a temporary folder without installing PawnIO or touching tasks or processes. The pack holds `AirglowSetup.exe`, the three payloads under `payload\`, `LICENSE`, `THIRD_PARTY_NOTICES.md`, `licenses\` and the full install guide.
- **Portable stays portable.** `Airglow.exe` and the portable zip still run on their own, and direct USB lighting for supported NZXT and ASUS Aura controllers still works without any backend.

## Loopback, security and reliability

- **Loopback-only servers.** LibreHardwareMonitor's web server is configured on `127.0.0.1:8085`; OpenRGB's SDK server is started on `127.0.0.1:6742` with `--noautoconnect`. Neither is reachable from your network, and no inbound firewall rule is needed. Optional LibreHardwareMonitor Basic Auth settings are preserved when setup merges its config.
- **Elevated tasks run from an admin-owned folder.** The managed backend lives in `%ProgramFiles%\Airglow\Backend`, not in a user-writable folder.
- **Safer, repeatable setup.** Payloads are verified before anything changes. Already-running `LibreHardwareMonitor.exe` / `OpenRGB.exe` processes are stopped so files and ports are free. If Task Scheduler refuses to start a backend, setup falls back to a direct start and records a warning. A failed run still leaves `setup-result.json` and `setup.log`, and the backend manifest once extraction has begun, so it can be diagnosed and repaired.
- **Existing settings survive.** A managed backend from an earlier install is replaced in place, keeping its `LibreHardwareMonitor.config` (including authentication settings). Airglow's own settings and profiles are untouched.

## Upgrading from 2.10.0

- The in-app updater still updates `Airglow.exe`. After updating, **Settings → Sensors and devices** → **Full install** shows **Update backend** when the installed helper is older than the app; it downloads the helper pack for the app's release (falling back to the latest release), verifies its SHA-256 and refreshes the managed backend. Re-running the installer also refreshes everything. Coming from 2.10.0 with no managed backend yet, click **Install everything** in **Settings → Sensors and devices**, or run the 3.0.0 installer.
- If you already run LibreHardwareMonitor or OpenRGB yourself, setup stops running LHM/OpenRGB processes and uses the managed copies on the default ports. A separate LHM/OpenRGB installation elsewhere is not deleted; you can point Airglow's endpoints at your own copies under **Settings → Sensors and devices** instead.
- An existing PawnIO 2.2.0 or newer is detected and skipped; older versions are upgraded.
- You don't need to close Airglow first: the installer stops a running copy before replacing files, and the uninstaller stops Airglow and the backends before removing anything.
- Windows 10 (1809 or newer) or Windows 11, 64-bit, as before. No Visual C++ Redistributable is needed.
- Airglow is still unsigned, so SmartScreen may warn. Check the SHA-256 against `SHA256SUMS.txt` before running.

## Downloads

- **`Airglow-Setup-windows-x64.exe`** (and versioned **`Airglow-Setup-3.0.0-windows-x64.exe`**): recommended one-click full installer (Airglow + LibreHardwareMonitor 0.9.6 + PawnIO 2.2.0 + OpenRGB 1.1).
- **`Airglow.exe`**: standalone portable Windows x64 executable.
- **`Airglow-Helper-windows-x64.zip`**: fixed-name helper pack (~32 MB) used by portable Airglow's in-app setup, and for manual or offline backend setup.
- **`Airglow-3.0.0-windows-x64-portable.zip`**: portable archive with `Airglow.exe`, `airglow.ico`, `README.md`, `LICENSE`, the full install guide, the third-party notices and `licenses/`.
- **`SHA256SUMS.txt`**: SHA-256 checksums.

---

**Website & guides:** [airglowrgb.com](https://airglowrgb.com/) · [Download & install guide](https://airglowrgb.com/download/) · [Full install guide](https://github.com/Heavenlystorm/airglow/blob/v3.0.0/docs/FULL_INSTALL.md) · [Third-party notices](https://github.com/Heavenlystorm/airglow/blob/v3.0.0/THIRD_PARTY_NOTICES.md) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
