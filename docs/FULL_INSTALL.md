# Airglow full install guide for Windows

For Ubuntu, Debian or Fedora, see [Airglow for Linux](https://airglowrgb.com/linux/) or open `LINUX.md` in the packaged `docs` folder.

For everyday use, choose the [stable Windows installer](https://github.com/Heavenlystorm/airglow/releases/latest/download/Airglow-Setup-windows-x64.exe) and keep hardware setup selected. The installer contains the app, hardware tools, driver and runtime. It can finish setup without downloading dependencies. The Stable and Beta channels both check for Windows updates only.

To try the ASUS onboard lighting change, see the [4.0.3 beta 1 test instructions](https://github.com/Heavenlystorm/airglow/releases/tag/v4.0.3-beta.1). You can use the portable ZIP without replacing your installed app.

Airglow runs on 64-bit Windows 10 (1809 or newer) and Windows 11. You can install
the app for your account without administrator rights. Sign in with a Windows
administrator account if you want setup to manage sensors, fan control and OpenRGB.

This guide covers what the installer does, what starts at sign-in, the portable/in-app
setup, repair and uninstall, and what to do when something goes wrong. For the download
page see [airglowrgb.com/download](https://airglowrgb.com/download/).

## What you get

| Component | Version | What Airglow uses it for | License |
| --- | --- | --- | --- |
| Airglow | 4.0.3-beta.1 | The app, tray icon, lighting, fan curves and automations | MIT |
| LibreHardwareMonitor | 0.9.6 | 200+ sensors, motherboard and cooler fan channels, fan duty write-back over its loopback web server (`127.0.0.1:8085`) | MPL-2.0 |
| PawnIO | 2.2.0 | Kernel driver that LibreHardwareMonitor and OpenRGB use for low-level hardware access | GPL-2.0-or-later with the PawnIO special exception (official signed `PawnIO_setup.exe` redistributed unmodified) |
| OpenRGB | 1.1 | GPU, RAM, keyboard and other RGB devices over its loopback SDK server (`127.0.0.1:6742`) | GPL-2.0-or-later (the archive also bundles Qt 6.8.3 under LGPL-3.0 and other components) |
| Microsoft Visual C++ runtime | 14.52.37025 | OpenRGB needs it (14.44 or newer). Installed only when it is missing or older | Microsoft license terms (official signed `vc_redist.x64.exe` redistributed unmodified) |

Direct USB lighting for supported NZXT and ASUS Aura controllers still works inside
Airglow without any backend. The bundled backends add sensors and fan headers
(LibreHardwareMonitor) and OpenRGB-supported lighting (OpenRGB).

The Windows backends are **unmodified upstream releases**. Setup configures
LibreHardwareMonitor and gives its bundled OpenRGB server a private profile.
If you confirm a supported LED count change, OpenRGB updates that profile. Versions, hashes,
source links and the full list of bundled components are in
[THIRD_PARTY_NOTICES.md](https://github.com/Heavenlystorm/airglow/blob/main/THIRD_PARTY_NOTICES.md) and
[`licenses/`](https://github.com/Heavenlystorm/airglow/tree/main/licenses). Copies of both
also sit next to this guide in the app folder.

## Download options

The files below belong to [4.0.3 beta 1](https://github.com/Heavenlystorm/airglow/releases/tag/v4.0.3-beta.1). The portable app shares your existing settings. Run one copy at a time.

| Asset | What it is |
| --- | --- |
| `Airglow-Setup-windows-x64.exe` | Same full installer as the versioned file below. Each release has its own copy. The `/releases/latest/download/` link always points to Windows Stable. |
| `Airglow-Setup-4.0.3-beta.1-windows-x64.exe` | Full Windows installer for 4.0.3-beta.1. |
| `Airglow-Helper-windows-x64.zip` | Helper pack for portable Airglow (about 51 MB). The in-app setup downloads this fixed-name pack for its own release (falling back to the latest release); you can also download it by hand for offline or manual setup. |
| `Airglow.exe` | Standalone portable executable. |
| `Airglow-4.0.3-beta.1-windows-x64-portable.zip` | Portable archive with `Airglow.exe`, `Preview.cmd`, `airglow.ico`, `README.md`, `LICENSE`, `FULL_INSTALL.md`, `THIRD_PARTY_NOTICES.md` and `licenses/`. |
| `SHA256SUMS.txt` | SHA-256 checksums for all release assets. |

The full installer, portable archive and helper pack each include an offline
`docs` folder. Start with `LIGHTING_CHANNELS.md` for wiring
and `HARDWARE_TESTS.md` for reporting a missing or unreliable device. The
standalone `Airglow.exe` update leaves your installed documentation in place.

To check a download in PowerShell:

```powershell
Get-FileHash .\Airglow-Setup-windows-x64.exe -Algorithm SHA256
```

Compare the result with the line for that file in `SHA256SUMS.txt`. Releases also include GitHub Actions build provenance attestations you can verify with `gh attestation verify .\Airglow-Setup-windows-x64.exe --owner Heavenlystorm`. The setup helper also checks the bundled payloads against the hashes pinned in `payload.lock.json` (compiled into `AirglowSetup.exe`) before it installs anything.

Airglow is unsigned. If Windows SmartScreen shows a warning, check the file against
the matching release and verify its provenance. Stop if the checksum differs or the
source is uncertain. See [Verify your download](https://airglowrgb.com/download/#windows-warning).

## What the installer does

1. **Installs Airglow for your account.** The app goes into
   `%LOCALAPPDATA%\Programs\Airglow`. Its Start Menu folder contains Airglow,
   Airglow Preview, this guide and the uninstaller. You can request a desktop shortcut. On a
   fresh install, the tray app starts at sign-in by default. Change this on the
   confirmation screen or under **Settings → General**. Upgrades preserve your
   existing sign-in choice. The installer also includes the README, license and
   third-party notices.
2. **Sets up the optional hardware tools.** On **Ready to Install**, leave
   **Set up sensors, fan control and OpenRGB** selected to run the steps below.
   This requires a Windows administrator account. Clear the checkbox to keep
   using your own tools or leave existing services unchanged. You can add the
   managed tools later in **Settings → Sensors and devices**.

   When upgrading from 3.2.1, the hardware option starts checked.
   The installer remembers this checkbox on future upgrades, including silent
   runs. To change it, run the full installer again and review **Ready to Install**.
   Pass `/NOBACKEND` to skip hardware setup for one run while keeping the saved
   choice. For unattended installs, pass it on each run that should skip hardware.
   `/NOAUTOSTART` skips adding a sign-in entry and `/DESKTOPICON` creates a shortcut.
3. **Installs PawnIO 2.2.0** if it is missing or older than the bundled version. If
   PawnIO is already installed at 2.2.0 or newer, that step is skipped.
4. **Unpacks LibreHardwareMonitor 0.9.6** into
   `%ProgramFiles%\Airglow\Backend\LibreHardwareMonitor` and writes or merges
   `LibreHardwareMonitor.config` so its web server listens on `127.0.0.1:8085` and it
   starts minimized to the tray. Existing LHM settings, including any Basic Auth
   settings, are kept.
5. **Unpacks OpenRGB 1.1** into `%ProgramFiles%\Airglow\Backend\OpenRGB`.
6. **Installs the Microsoft Visual C++ runtime** when OpenRGB is selected and the runtime
   is missing or older than 14.44. OpenRGB is built with Microsoft's compiler and does
   not start without it. Setup runs Microsoft's own signed `vc_redist.x64.exe` silently
   and checks the runtime DLLs afterwards. If the runtime still can't be installed,
   OpenRGB is unpacked but not started or registered, and setup tells you to click
   **Repair full install** later. Sensors and fan control are not affected.
7. **Sets up sign-in for the installing account.** Airglow starts its own sensors
   and, if the local SDK port is free, a private OpenRGB server. Setup recognizes
   existing servers even if they currently report zero controllers.
8. **Avoids competing services.** Managed setup may stop other LibreHardwareMonitor
   copies. It only disables competing sign-in entries after confirming the managed
   sensor service is available. It leaves external OpenRGB processes and
   startup entries alone. A busy port without a valid SDK response is reported
   separately. See [using existing tools](#i-already-run-librehardwaremonitor-or-openrgb-myself).
9. **Starts both backends and checks them.** Setup waits for LibreHardwareMonitor's web
   server on `127.0.0.1:8085` and OpenRGB's SDK server on `127.0.0.1:6742`, and reports
   whether each one came up.
10. **Writes the setup records** described under [Where things go](#where-things-go).
    If setup asks for a restart, restart Windows and open Airglow. Choose **Finish setup**
    if prompted. The included files stay on your PC, ready to use offline.

The installer's finish page lists anything setup wants you to know, such as an entry it
turned off or a backend that did not start. Check **Devices** for readings after launch.

Before upgrading, choose **Quit Airglow** in the system tray. Closing the window
can leave Airglow running. Quitting lets the app save pending changes and hand
back fan control. From 3.3.0 you can also press **Ctrl + K**, search for
**Quit Airglow** and confirm. If setup reports a running copy, quit it and retry.

When upgrading from Airglow 1.x, setup checks that the old copy has closed. Setup leaves
its registration intact until it can proceed. After the upgrade, setup removes
the old **Installed apps** and startup entries but leaves the old files in
`%LOCALAPPDATA%\Airglow`. Check for legacy OpenRGB tasks if multiple services start.

The helper and payloads are installed into the app folder as `AirglowSetup.exe` and
`backend\payload\`, which is what lets the installed app re-run setup and repair without
downloading anything when the bundled helper matches the app version. (After an app
update, the card may fetch the matching helper pack for the new version.)

If hardware setup fails, check `%LOCALAPPDATA%\Airglow\setup.log` and retry under
**Settings → Sensors and devices** using a Windows administrator account.
If the helper could not start, run the full installer again. When backend
setup completes cleanly with no notes, the installer skips the finish page and launches
Airglow automatically (pass `/NOLAUNCH` to skip auto-launch). When there are setup notes,
an error, or PawnIO or the Visual C++ runtime requests a restart, the finish page is shown
to display the notes or prompt to restart Windows instead. (Pass `/NOBACKEND` to the
installer if you want to skip the elevated backend step.)

### What runs as administrator, and what does not

| Item | Runs as | Notes |
| --- | --- | --- |
| Airglow (`Airglow.exe`) | Your normal account | Per-user app in `%LOCALAPPDATA%\Programs\Airglow`; no admin rights needed. |
| `Airglow Sensors` | Installing account, highest available privileges | Runs `LibreHardwareMonitor.exe` at sign-in. LHM needs elevation for motherboard and cooler fan control. |
| `Airglow OpenRGB` | Installing account, highest available privileges | Runs `AirglowOpenRGB.exe` at sign-in. The launcher checks the local port before starting the private server. |
| `%ProgramFiles%\Airglow\Backend` | Machine-wide, admin-owned | The elevated tasks run binaries from here, not from a user-writable folder. |

## What starts at sign-in

- **Airglow** starts in the tray by default on a fresh install. Change **Start Airglow
  at sign-in** under **Settings → General**. For unattended installs, `/NOAUTOSTART`
  skips creating a startup entry.
- **Airglow Sensors** — starts `LibreHardwareMonitor.exe` 5 seconds after you sign in.
  The task runs in your interactive session with the highest available privileges, has
  no execution time limit, does not stop on battery power, and restarts up to three
  times (one minute apart) if it fails.
- **Airglow OpenRGB** — starts the headless OpenRGB SDK server 8 seconds after you sign
  in, bound to `127.0.0.1:6742` with `--noautoconnect`, with the same Task Scheduler
  settings as the sensors task.

`Airglow Sensors` and `Airglow OpenRGB` are single-account tasks pointing at the account
that last ran setup. On a shared PC with multiple administrator accounts, running setup
under another administrator account updates the sign-in tasks to point at that account
while sharing the installed backend files in `%ProgramFiles%\Airglow\Backend`. Standard
(non-admin) accounts cannot auto-elevate `LibreHardwareMonitor.exe` through Task
Scheduler.

You do not need to open Task Scheduler to use Airglow. The tasks are visible there under
the names `Airglow Sensors` and `Airglow OpenRGB` if you want to check or restart them.

If your own OpenRGB SDK server is active during setup, Airglow uses it and
omits the second lighting task. To switch, close your server and choose
**Repair full install**. The private server keeps its settings under
`%ProgramFiles%\Airglow\Backend\OpenRGBProfile\OpenRGB`.

Airglow records disabled LibreHardwareMonitor entries in
`%ProgramFiles%\Airglow\Backend\backend.json` under `disabled_autostarts`.
Uninstall uses that list to restore the previous sign-in entries.

## Installing step by step

1. Download `Airglow-Setup-windows-x64.exe` and verify the checksum before running it.
2. Review **Ready to Install**. Select the hardware option for the managed
   tools. Leave it unchecked if you already run your own copies or use a standard
   Windows account. Choose your sign-in and shortcut preferences. Save any changes
   in LibreHardwareMonitor before clicking **Install**. Managed setup may
   stop the existing sensor process.
3. For managed hardware, approve the Windows prompt. Declining leaves the desktop
   app installed. Use **Settings → Sensors and devices** to finish setup later.
4. Restart Windows if requested. Otherwise open Airglow from the Start Menu or
   tray if setup has not already launched it.

### Your first session

On a new profile, pick **Lighting**, **Fans** or **Sensors**. The guide shows what
Airglow can reach. Use **Rescan** after connecting a controller. You can leave with
**Esc** and return through **Ctrl + K → Setup guide**.

- In **Lighting**, use the sample rig to try effects. When Airglow detects your
  controller, review the mapped zones in **Devices** before editing a zone.
- In **Fans**, check your temperature source and the available controls. Opening
  this page leaves the current fan modes in place.
- In **Devices**, search the sensor list and use **Pin** to add a reading to
  Overview. Cached readings mean Airglow is trying to reconnect. Simulated readings
  are labeled. New regular profiles start with simulation off.

To explore the app alongside an existing install, choose **Airglow Preview**
in the Start menu or open `Preview.cmd` in the extracted portable folder.
The 3.3.0 installer adds the Start menu shortcut. If you updated the app
from within Airglow, run `.\Airglow.exe --preview` in the app folder.
This opens a separate sample profile under `%APPDATA%\Airglow-rs\Preview`. The
preview disables device output, system setup, global hotkeys and automatic updates.
Close it and run Airglow normally to connect real devices.

### Find your dashboard after an upgrade

**Chapters** is the default in 4.0. Airglow adds a **Cooling** workspace on the first launch with the old default design, Aurora, if a slot is available. Use **Overview → Workspaces** to reopen a saved layout. Other selected designs stay active. Choose **Settings → Appearance → Aurora** to return to the previous look. To add Cooling manually, create a workspace using the **Cooling** template.

### Set up the lights attached to a controller

1. Choose **Devices → Set up LEDs**. Match the controller and channel to your
   wiring. The [hardware finder](https://airglowrgb.com/supported-hardware/#finder)
   can help identify the exact revision.
2. Select a part or enter a custom count. Choose **In series** for a continuous
   chain or **Mirrored** for branches that repeat the same colors.
3. Review any change to the bundled OpenRGB profile separately. Airglow checks
   that it owns the service and that the output supports the requested count.
   If you manage your own server, change its zone length there and rescan.
   If you use the bundled server and Airglow cannot verify it after an
   app-only update, see [Updating Airglow](#updating-airglow).
4. Choose **Check lights**. Check the end colors and direction before saving
   the local layout. Recheck the count after restarting the service. After a
   timeout, rescan before making another change.

For a missing or unreliable device, **Devices → Hardware report** lets you choose
the results, review the exact text and copy it. Nothing is uploaded. A blank
GitHub issue opens only if you choose it. Include the test date and steps if
you share an observation. Keep your full settings backup private.

### Restore a backup or undo an import

Open **Settings → Backup and diagnostics**. Choose **Browse…** to select a rig
backup or an Airglow config file. Choose **Restore…** and review the file and
effect on your setup. A restore can immediately change lighting, fan curves and
enabled automations. Use only a backup you trust and check that its controls
match this PC.

Airglow saves a recovery copy before applying a manual restore or importing
1.x settings. Choose **Restore previous setup…** to recover it. The file is
`%APPDATA%\Airglow-rs\airglow-rig-before-import.json`. Each import replaces
that copy. Export a separate backup if you want to keep several versions.

Restoring a rig or manually importing 1.x settings keeps this PC’s sensor and
OpenRGB server addresses and whether OpenRGB is enabled. It also keeps sign-in
and tray behavior, hotkeys, the local API setting, window position and update
preferences. If the backup points to another sensor server, Airglow keeps
this PC’s server-specific fan assignments. Check the assignments after importing.
The preview stores its exports separately in `%APPDATA%\Airglow-rs\Preview`.

### Use your own services

Open **Settings → Sensors and devices**. The managed defaults are
`http://127.0.0.1:8085` for LibreHardwareMonitor and `127.0.0.1:6742` for OpenRGB.
Editing an address leaves the running connection alone until you choose **Apply**
or press **Enter** in that field. Use **Revert** to restore the saved value or
**Use local address** to fill in the default, then **Apply**.

Only use a trusted destination. If you configured LibreHardwareMonitor credentials,
Airglow uses them at the new address. Finish or cancel Auto-Tune before switching.
Airglow asks the previous server to return its fans to Auto. A new server starts
with its own assignments, even when two boards use identical header names.
Returning to a saved address restores its assignments after fresh readings arrive.
If the previous server cannot confirm the handover, check its fans, reconnect
and return them to Auto before running in-app repair.

## Portable Airglow and in-app setup

Portable copies (`Airglow.exe` or the portable zip) do not include the backends. You can
still get the same managed backend without leaving the app. Open **Settings → Sensors and
devices** and find the **Full install** card. The primary button follows the state of the
backend:

| Button | When it is shown | What the helper does |
| --- | --- | --- |
| **Install everything** | No managed backend is installed. | Installs the bundled LibreHardwareMonitor, PawnIO and OpenRGB copies into Program Files and starts them at sign-in. |
| **Repair full install** | A backend install or manifest exists and no component update is available. | Reinstalls the managed copies and restarts the sign-in tasks. |
| **Finish setup** | Windows had to restart before setup could replace the driver or install the runtime. | Uses the files included with Airglow and requests Windows administrator approval to finish the installation. |
| **Update backend** | The installed manifest lists an older LibreHardwareMonitor, OpenRGB or PawnIO version, or a different archive checksum for the same LibreHardwareMonitor or OpenRGB version. | Updates the managed copies to the bundled versions and restarts the sign-in tasks. |

Use **Check again** after a restart or a connection change. Open **Show details**
to see the components and setup result. To remove the managed tools while keeping
Airglow installed, choose **Show details → Remove backend… → Confirm removal**.
Cancel or press **Esc** to leave them in place.

The setup action on the **Fans** page uses the same helper. For a new install,
choose **Set up automatically**. You can also start in Settings.

1. Click **Install everything** (or **Repair full install** / **Update backend**).
2. If a current helper is bundled with the app (an installed copy) or already unpacked,
   Airglow uses it immediately. Otherwise, Airglow downloads
   `Airglow-Helper-windows-x64.zip` and `SHA256SUMS.txt` from the GitHub release for its
   own version (`v4.0.3-beta.1`), falling back to the latest release if that tag is not
   available, verifies the zip's SHA-256, and caches the ~51 MB pack in
   `%LOCALAPPDATA%\Airglow\setup-cache\`.
3. Airglow unpacks downloaded tools to `%LOCALAPPDATA%\Airglow\helper-pack\extracted`.
   Before requesting administrator approval, it waits for the sensor service to
   confirm automatic control of the fans it was driving. In-app setup with a
   custom sensor address leaves separate sensor processes and sign-in entries alone.
4. The helper installs the driver, the backends and the sign-in tasks exactly as the
   installer does, then Airglow shows the result.

Install, repair and **Update backend** require a current helper. A verified cached
pack works offline. If you updated the app alone and have only an older helper,
run the matching full Windows installer or connect to download the helper pack.

### Manual and offline setup

For a machine without internet access, download `Airglow-Helper-windows-x64.zip` and
`SHA256SUMS.txt` on another PC, copy them over, verify the hash, then unzip the pack.
The pack contains `AirglowSetup.exe`, a `payload/` folder, `LICENSE`,
`THIRD_PARTY_NOTICES.md`, `licenses/` and this guide. Open PowerShell in the unpacked
folder.

**Optional package check.** Use the extracted helper `AirglowSetup.exe` for this
check. Only its `--install` command supports `--dry-run`. The check verifies and
extracts the payloads without changing drivers, scheduled tasks or running processes.
Never pass `--dry-run` to an installer or uninstaller. Older builds may ignore the
flag and proceed with installation or removal.
This example sets all four output paths explicitly so it also works with older helpers
that would otherwise write to the installed backend and setup files.

```powershell
$check = Join-Path $env:TEMP ("airglow-check-" + [guid]::NewGuid())
.\AirglowSetup.exe --install --dry-run --no-elevate `
    --backend-dir "$check\backend" --log-file "$check\setup.log" `
    --result-file "$check\setup-result.json" --summary-file "$check\summary.txt"
```

In this build, `--install --dry-run` puts any omitted outputs in a fresh temporary
folder and prints that folder's path. Look for the extracted files in `backend\`,
the log in `setup.log`, the result in `setup-result.json` and a short report in
`summary.txt`. The folder stays available for inspection after the check.
Dry runs ignore `AIRGLOW_BACKEND_DIR` and reject output paths inside
`%ProgramFiles%\Airglow`. Use a separate scratch folder for any overrides.

**Install the managed backend.** The following command installs the components
and registers the sign-in tasks. Windows asks for administrator permission if needed.

```powershell
.\AirglowSetup.exe --install
```

The helper finds `payload\` next to `AirglowSetup.exe` automatically; pass
`--payload-dir <folder>` if the payloads are somewhere else. Use `--components lhm` or
`--components openrgb` (or `--skip-lhm` / `--skip-openrgb`) to install or refresh only one
backend; omitting a component preserves an already-installed component and its sign-in
task on disk, removing that component's task only when its executable is absent.

## Where things go

| Path | What it is |
| --- | --- |
| `%LOCALAPPDATA%\Programs\Airglow` | Airglow app folder: `Airglow.exe`, `AirglowSetup.exe`, `airglow.ico`, `README.md`, `LICENSE`, `FULL_INSTALL.md`, `THIRD_PARTY_NOTICES.md`, `licenses\` and `backend\payload\` (the four payloads plus `payload.lock.json`). |
| `%ProgramFiles%\Airglow\Backend` | Managed backend root, with `backend.json` (the install manifest). |
| `%ProgramFiles%\Airglow\Backend\LibreHardwareMonitor` | Extracted LibreHardwareMonitor 0.9.6 and its generated/merged config. |
| `%ProgramFiles%\Airglow\Backend\OpenRGB` | Extracted OpenRGB 1.1 and its Qt DLLs. |
| `%ProgramFiles%\PawnIO` | PawnIO driver files and uninstaller (if PawnIO is installed). |
| `%APPDATA%\Airglow-rs\config.json` | Airglow settings and profiles. |
| `%APPDATA%\Airglow-rs\lhm-auth.json` | Optional LibreHardwareMonitor HTTP Basic Auth credentials. |
| `%LOCALAPPDATA%\Airglow\setup.log` | Step-by-step setup log, including warnings and errors. Rotates to `setup.log.old` once it passes 2 MB. |
| `%LOCALAPPDATA%\Airglow\vcredist.log` | Microsoft's own log from the Visual C++ runtime installer, written only when setup ran it. |
| `%LOCALAPPDATA%\Airglow\setup-result.json` | Machine-readable result of the last setup run. |
| `%LOCALAPPDATA%\Airglow\status.json` | Written by `AirglowSetup.exe --status`. |
| `%LOCALAPPDATA%\Airglow\helper-pack\extracted` | Unpacked helper pack used by portable Airglow. |
| `%LOCALAPPDATA%\Airglow\setup-cache\Airglow-Helper-windows-x64.zip` | Cached helper pack download. |

## Verify and repair

### From Airglow

**Settings → Sensors and devices** shows the managed setup status and the current
connections separately. Open **Show details** for the installed components, sign-in
tasks, helper and setup result. **Check again** reloads the status and triggers a
hardware rescan. Look in **Devices** for live readings and controllers.

If the backend is missing, choose **Install everything**. To reinstall managed copies
and restart their tasks, choose **Repair full install**. If Airglow reports
**Backend update available**, choose **Update backend**.

### From the command line

The helper writes a JSON status snapshot without changing anything:

```powershell
cd "$env:LOCALAPPDATA\Programs\Airglow"
.\AirglowSetup.exe --status
```

`--status` prints the snapshot and writes `%LOCALAPPDATA%\Airglow\status.json`. It
reports whether the helper is elevated, whether each component is installed, running and
ready, whether PawnIO is detected, whether the two tasks exist, and the full manifest.
It does not need administrator rights.

Quick manual checks:

```powershell
# LibreHardwareMonitor's loopback web server (should return JSON)
Invoke-WebRequest http://127.0.0.1:8085/data.json -UseBasicParsing | Select-Object StatusCode

# OpenRGB SDK server listening on loopback port 6742
Get-NetTCPConnection -LocalPort 6742 -State Listen -ErrorAction SilentlyContinue

# The two sign-in tasks
Get-ScheduledTask -TaskName 'Airglow Sensors','Airglow OpenRGB' | Format-Table TaskName,State
```

### Repairing an install

Re-running setup is the repair path:

- **Installed copy:** run the installer again with **Set up sensors, fan control
  and OpenRGB** selected, or use the action under **Settings → Sensors and devices**.
- **Portable copy:** choose **Install everything**, **Repair full install** or
  **Update backend**, whichever appears under **Settings → Sensors and devices**.
- **Manual:** run `AirglowSetup.exe --install` from an elevated prompt.

A re-run stops the two tasks and any running `LibreHardwareMonitor.exe` / `OpenRGB.exe`
processes, re-extracts both backends from the verified payloads, re-registers the tasks,
starts the backends and checks the loopback servers. Existing LibreHardwareMonitor
settings, including Basic Auth settings, are preserved. Pass `--no-stop-existing` to the
helper if you do not want it to stop already-running LHM/OpenRGB processes (for example
when another copy you manage yourself is running).

If you want to start over completely, run the uninstaller, keep PawnIO if you like, and
install again.

## Uninstall

Choose **Quit Airglow** in the system tray. Close Airglow Preview too if it is
running. Use **Start Menu → Airglow → Uninstall Airglow**, or **Settings → Apps →
Installed apps → Airglow → Uninstall** (**Apps & features** on Windows 10).
The uninstaller stops the two sign-in tasks and managed backend processes, then removes

- the Airglow app folder and its Start Menu folder (**Airglow**, **Airglow Preview**,
  **Full install guide**, **Uninstall Airglow**),
- the desktop shortcut, if you created one,
- the start-with-Windows entries (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Airglow`
  and its `StartupApproved\Run\Airglow` override),
- the `Airglow Sensors` and `Airglow OpenRGB` scheduled tasks,
- `%ProgramFiles%\Airglow\Backend` (both backends and the manifest, plus the empty
  `%ProgramFiles%\Airglow` parent folder).

It also turns back on any start-with-Windows entries of other LibreHardwareMonitor or
OpenRGB copies that setup turned off. An entry you changed yourself in the meantime is
left as you set it, and one that no longer exists is skipped.

If there are managed tools or tasks to remove, the uninstaller asks for administrator
rights (UAC) before deleting app files. If you decline that prompt
or the elevated cleanup fails, the uninstaller lets you retry or aborts cleanly without
removing Airglow or its uninstaller (`unins000.exe`), so you can try again later. You can
also remove the backend directly from an elevated prompt with
`AirglowSetup.exe --uninstall`.

If `AirglowSetup.exe` is missing while the managed backend remains, silent
uninstall stops. In the interactive uninstaller, choose **Cancel**. Run the
full installer with `/NOBACKEND` to restore the helper, then uninstall again.
Choosing **OK** removes only the app and leaves the managed tools and tasks.

By default the uninstaller **leaves the PawnIO driver installed**. Other hardware tools
can share PawnIO, so removing it is a separate decision. The uninstaller does not ask
about it and does not remove it unless you explicitly pass `/REMOVEPAWNIO` to the
uninstaller.

What stays unless you remove it yourself:

- **PawnIO driver.** Remove it from **Settings → Apps → Installed apps → PawnIO**, pass
  `/REMOVEPAWNIO` to Airglow's uninstaller, or run
  `AirglowSetup.exe --uninstall --remove-pawnio` from an elevated prompt.
- **Airglow settings**, profiles and effects in `%APPDATA%\Airglow-rs` (so a reinstall
  keeps your setup). Delete that folder to remove them; take a rig backup first if you
  want to keep profiles.
- **OpenRGB's own user settings**, if OpenRGB stored any.
- **Setup logs and results** in `%LOCALAPPDATA%\Airglow`. Delete that folder to remove
  them, including any cached helper pack.

The uninstaller does not need to be run manually: if you delete the Airglow folder by
hand instead, the two sign-in tasks and the `%ProgramFiles%\Airglow\Backend` folder can be
left behind, so prefer the uninstaller.

## Troubleshooting

### "Administrator permission was declined" or setup keeps asking for admin

The backend install needs one UAC approval. If you click **No**, the helper records
`Administrator permission was declined.` and exits with code `5`. The installer leaves
Airglow installed and tells you to open **Settings → Sensors and devices** and use
**Install everything** or **Repair full install** when you are ready; nothing is
installed for the backend until you do.

- The **Full install** card notes that the UAC prompt may appear behind other windows.
  Keep Airglow open, and check the taskbar if the prompt does not come to the front.
- **Standard (non-admin) accounts:** the app itself installs per user without admin, and
  portable direct USB lighting works without admin, but the managed backend requires an
  administrator account. `LibreHardwareMonitor.exe` requires administrator privileges,
  and Windows Task Scheduler cannot auto-elevate a task for a standard (non-admin) user,
  so `AirglowSetup.exe` fails backend setup on standard accounts even if an admin
  approves UAC once. Run setup while signed in to an administrator account to use managed
  sensors and motherboard fan control.
- **No administrator on the PC:** you can still use Airglow as a portable app with
  direct USB lighting (NZXT/ASUS), but without the managed backend you lose
  LibreHardwareMonitor sensors and fan control and OpenRGB lighting.
- **UAC disabled or blocked by policy:** run setup from an elevated prompt, or check
  with your administrator.

### A restart is required after PawnIO or the Visual C++ runtime

Restart Windows and sign in to the account that started setup. Open Airglow from
the Start menu or the tray. If Windows had to remove an old driver or finish an
update first, choose **Finish setup** and approve the Windows prompt. Airglow
uses the local installer files. If you decline, you can retry in **Settings →
Sensors and devices**. Check **Devices** for readings before setting up fan control.

The helper returns code `3010` for both kinds of restart. In `setup-result.json`,
`reboot_required` means Windows must restart. If `resume_after_restart` is also
true, the first step succeeded and hardware setup still needs your approval.
When Windows can activate the installed files on its own, no second approval is needed.

### SmartScreen or "Windows protected your PC"

Airglow's executables are unsigned. Match the filename and SHA-256 to the same
release's `SHA256SUMS.txt`. Verify its build provenance where available. If either
check fails, leave the file closed and obtain a fresh copy from the release page.

### I already run LibreHardwareMonitor or OpenRGB myself

- If your OpenRGB SDK server is already running on `127.0.0.1:6742`, setup
  keeps it and skips the extra lighting task. A server with no connected lights
  is still a valid server. The private launcher will also check the port at sign-in.
- To use the included server instead, close your own server and choose
  **Settings → Sensors and devices → Repair full install**. If an earlier
  release turned off your OpenRGB sign-in entry and you prefer your own server,
  re-enable that specific entry in **Task Manager → Startup apps** or Task Scheduler.
- Hardware setup may stop a separate LibreHardwareMonitor process and disable
  its sign-in task, Run entry or Startup folder shortcut. The finish page lists
  changes. To keep full control of your sensor server, clear hardware setup.
- Managed upgrades preserve readable settings, including Basic Auth, and keep an
  existing `LibreHardwareMonitor.config.bak`. If setup cannot read the current file
  and a different backup already exists, it stops before replacing either file.
  Keep both files somewhere safe before retrying.
- An existing PawnIO 2.2.0 or newer is detected and left alone; older versions are
  upgraded.
- If you want Airglow to use a different LHM or OpenRGB endpoint, set it under
  **Settings → Sensors and devices**. The managed backend itself always uses `8085` and
  `6742`.

### "MSVCP140.dll was not found" or OpenRGB stays off

OpenRGB needs the Microsoft Visual C++ runtime 14.44 or newer. Setup installs it when it
is missing, but if Windows Update or another installer was busy, or the install was
blocked, the finish page says the runtime could not be installed and OpenRGB is left
off. Restart Windows if requested, then choose **Finish setup** if offered.
Otherwise choose **Repair full install** under **Settings → Sensors and devices**.
If it still fails, confirm that Windows
has finished updating and rerun the full installer. The bundled copy includes
the required runtime. The runtime log is
`%LOCALAPPDATA%\Airglow\vcredist.log`.

### Sensors or fan headers are missing

1. Check that the `Airglow Sensors` task exists and is running, and that
   `http://127.0.0.1:8085/data.json` responds.
2. If you just installed PawnIO, reboot and check again.
3. Re-run setup (**Install everything** or **Repair full install**), or run the
   installer again, so the payloads are verified and re-extracted.
4. Check the end of `%LOCALAPPDATA%\Airglow\setup.log` and `setup-result.json` for the
   last error or warning.
5. Some sensors and fan controls depend on the motherboard or cooler and on PawnIO's
   low-level access; if a device is not supported by LibreHardwareMonitor, it will not
   appear in Airglow either.
6. If Task Scheduler is restricted by policy, setup falls back to starting
   LibreHardwareMonitor directly and records a warning. It will work for the current
   session but may not start at the next sign-in until the policy is relaxed.

### OpenRGB devices are missing

1. Check **Settings → Sensors and devices**. An existing OpenRGB server can
   provide lighting without an `Airglow OpenRGB` task. If another program is
   occupying port `6742`, close it and choose **Repair full install**.
2. OpenRGB needs a moment, especially on first start; Airglow retries every 10 seconds.
3. Some devices (RAM, older motherboards, some SMBus devices) need PawnIO and
   administrator rights, which the `Airglow OpenRGB` task provides. A reboot after
   PawnIO setup may be needed first.
4. Close competing RGB software (NZXT CAM, Armoury Crate, iCUE, SignalRGB, MSI Center).
   Airglow's conflict guard warns about these on the **Devices** page.
5. Re-run setup if the OpenRGB folder looks incomplete; the helper re-extracts it from
   the verified archive.

### Ports 8085 or 6742 are already in use

The managed backend expects `127.0.0.1:8085` (LibreHardwareMonitor) and `127.0.0.1:6742`
(OpenRGB). Find the owner of a port with:

```powershell
Get-NetTCPConnection -LocalPort 8085,6742 -State Listen -ErrorAction SilentlyContinue |
  Select-Object LocalAddress,LocalPort,OwningProcess
```

Stop the other program, or point Airglow's endpoint settings at the service you want to
use. If the managed backend reports that a server is "running but not ready yet", Airglow
keeps retrying and the setup log has the details.

### Loopback and security

Both backends listen on loopback only:

- LibreHardwareMonitor's web server is configured with `listenerIp = 127.0.0.1` on port
  `8085`. If you enable HTTP Basic Auth in LibreHardwareMonitor, put matching
  `user` and `password` fields in `%APPDATA%\Airglow-rs\lhm-auth.json` and choose
  **Reconnect** in Airglow. The setup helper preserves existing authentication
  settings when it merges `LibreHardwareMonitor.config`.
- The included OpenRGB service uses `OpenRGB.exe --server --server-host 127.0.0.1 --server-port 6742
  --noautoconnect --config <private-profile>`. It binds to loopback and, per OpenRGB's
  `--noautoconnect` option, it does not try to auto-connect to a local server at startup.

Some practical consequences:

- Other PCs on your network cannot reach either server, and no Windows Firewall inbound
  rule is needed. Windows Firewall prompts are not expected for loopback listeners.
- Loopback does not mean private: any program running on your PC can connect to these
  ports, whatever account it runs under. These services can change fan speeds and
  lighting, and LibreHardwareMonitor and OpenRGB use low-level hardware access. Only run
  software you trust.
- Airglow's own localhost API (`127.0.0.1:17421`) is separate; it requires a bearer token
  from `%APPDATA%\Airglow-rs\ipc.token` and rejects browser `Origin` headers. Both
  backends can be stopped by disabling or ending their sign-in tasks, or removed by
  uninstalling Airglow's backend.

### Setup log and result files

`%LOCALAPPDATA%\Airglow\setup.log` records each step: payload verification, driver
detection and install, task registration, backend start and readiness warnings. When it
grows past 2 MB, the next run renames it to `setup.log.old` and starts a fresh log.
`%LOCALAPPDATA%\Airglow\setup-result.json` is the structured result of the last run:

| Field | Meaning |
| --- | --- |
| `ok` | `true` when setup completed. A reboot-required result is still `ok: true`. |
| `exit_code` | `0` success, `3010` success with a restart required, `1` error, `2` bad arguments, `5` UAC declined or helper not elevated. |
| `message` | Human-readable outcome, for example `Airglow full install finished.` |
| `reboot_required` | `true` when PawnIO or the Visual C++ runtime needs a restart to finish. |
| `warnings` | Non-fatal notes, such as a backend that is starting but not ready yet. |
| `backend_dir`, `log_file` | Where the backend and log were written. |

`%ProgramFiles%\Airglow\Backend\backend.json` records the installed component versions
and hashes, the tasks, the target account and the helper version.

### Updating Airglow

In **Settings → Updates**, choose **Stable** and select **Check for updates**.
The in-app updater replaces only `Airglow.exe`. Your saved fan curves and
lighting assignments carry over. Airglow retains the quieter startup introduced
in 3.4.1 for the NZXT Control Hub (`1e71:2022`).

Run Airglow as your normal desktop user to update in place. If the app folder
requires administrator permission, quit Airglow and use the full Windows
installer. If hardware setup is in progress, let it finish before restarting.

If **Settings → Sensors and devices → Full install** shows **Update backend**,
choose it to refresh the managed tools. Airglow uses a current local helper or
downloads and verifies the helper pack. Running the new installer with hardware
setup selected also refreshes the managed tools.

An app-only update leaves the previous OpenRGB launcher in place. If you use
the bundled server and **Set up LEDs** directs you to OpenRGB, Airglow may be
unable to verify the older launcher. When you can safely restart the hardware
tools, return managed fans to Auto and choose **Repair full install** under
**Settings → Sensors and devices** or run the matching full Windows installer
with hardware setup selected. Then rescan in **Devices**. If you run OpenRGB
yourself, keep using its own zone editor.

## Advanced: helper command line

`AirglowSetup.exe` is both the installer's backend helper and the helper that portable
Airglow downloads.

| Command | What it does |
| --- | --- |
| `--install` | Verify payloads, install PawnIO if needed, unpack backends, register tasks, start and verify them. Elevates via UAC unless already elevated. |
| `--uninstall` | Stop and remove both tasks and the backend folder. Leaves PawnIO installed unless `--remove-pawnio` is given. |
| `--uninstall --remove-pawnio` | Also uninstall the PawnIO driver. |
| `--status` | Print and write a JSON status snapshot; does not change anything. |
| `--stop-app` | Ask Airglow in the app folder to close. If it stays in the tray, choose **Quit Airglow** and retry. |
| `--install --dry-run` | Verify and extract payloads in a new temporary folder. The [package check](#manual-and-offline-setup) shows how to override the backend, log, result and summary paths. Other commands reject `--dry-run`. |
| `--no-elevate` | Stay in the current token; useful for dry runs and tests. |
| `--components lhm,openrgb` | Install only the selected backends (default: both). `--skip-lhm` / `--skip-openrgb` also work. PawnIO is still installed if needed, because both backends use it. Omitting a component preserves an already-installed component and its sign-in task, removing the task only when that component's executable is absent. |
| `--backend-dir DIR` | Override the managed backend folder (default: `%ProgramFiles%\Airglow\Backend`). In elevated non-dry-run installs/uninstalls, this path is restricted to subfolders under `%ProgramFiles%\Airglow`. Set `AIRGLOW_BACKEND_DIR` to the same folder so Airglow finds it. |
| `--payload-dir DIR` | Where `LibreHardwareMonitor.zip`, `OpenRGB.zip`, `PawnIO_setup.exe` and `vc_redist.x64.exe` live. |
| `--app-dir DIR` | Airglow's program folder, recorded in the manifest. |
| `--user DOMAIN\User` | Account that owns the sign-in tasks (default: the current account). |
| `--log-file FILE`, `--result-file FILE` | Override `%LOCALAPPDATA%\Airglow\setup.log` and `setup-result.json`. |
| `--summary-file FILE` | Also write a short plain-text summary (status, message, up to six notes). The installer uses it for its finish page. |
| `--no-stop-existing` | Do not stop already-running LHM/OpenRGB processes or scheduled tasks during install, and leave other copies' start-with-Windows entries on. |
| `--json` | Accepted with `--status`; status is always printed as JSON. |
| `--help`, `--version` | Usage and helper version. |

Exit codes: `0` success; `3010` success, restart required; `1` error; `2` invalid
arguments; `5` UAC declined or elevation required.

Environment variables used by the helper and app: `AIRGLOW_BACKEND_DIR` (backend folder),
`AIRGLOW_HELPER_PACK` (local helper pack zip for in-app setup),
`AIRGLOW_HELPER_PACK_SHA256` (optional expected SHA-256 hex digest to verify
`AIRGLOW_HELPER_PACK` before unpacking), `AIRGLOW_HELPER_DIR` (folder with
`AirglowSetup.exe` + `payload\`), and `AIRGLOW_HELPER_PAYLOAD_DIR` (payload folder). `AIRGLOW_SETUP_FORCE_VCREDIST=1` makes the
helper run the bundled Visual C++ runtime installer even when the runtime is present; it
is meant for testing.

## License notes

Airglow is MIT licensed. The bundled backends keep their own licenses: LibreHardwareMonitor
is MPL-2.0, PawnIO is GPL-2.0-or-later with the PawnIO special exception (official signed
`PawnIO_setup.exe` redistributed unmodified), and OpenRGB is GPL-2.0-or-later; the
OpenRGB Windows archive also bundles Qt 6.8.3 under LGPL-3.0 and other third-party
components. Microsoft's Visual C++ runtime installer is redistributed unmodified under
Microsoft's terms and only runs when OpenRGB needs it. The installer copies `LICENSE`, `THIRD_PARTY_NOTICES.md` and `licenses/` into
the app folder, and the portable zip and helper pack include them too.

- [THIRD_PARTY_NOTICES.md](https://github.com/Heavenlystorm/airglow/blob/main/THIRD_PARTY_NOTICES.md) — versions, licenses, upstream
  sources, SHA-256 hashes and source-availability notes.
- [`licenses/`](https://github.com/Heavenlystorm/airglow/tree/main/licenses) — the license texts.
- Upstream project sources: [LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor),
  [PawnIO](https://github.com/namazso/PawnIO), [OpenRGB](https://github.com/CalcProgrammer1/OpenRGB),
  [Qt](https://github.com/qt).

Removing Airglow's backend does not remove the PawnIO driver by default, because other
hardware tools may rely on it. You can remove PawnIO separately as described under
[Uninstall](#uninstall). The notices are a factual inventory, not legal advice.

---

**Website & guides:** [airglowrgb.com](https://airglowrgb.com/) · [Download](https://airglowrgb.com/download/) · [Release notes for 4.0.3-beta.1](https://github.com/Heavenlystorm/airglow/releases/tag/v4.0.3-beta.1) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
