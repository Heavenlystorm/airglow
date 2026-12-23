# Airglow full install guide

Airglow 3.0 adds a one-click full install for Windows 10 (1809 or newer) and
Windows 11, 64-bit. The installer sets up Airglow together with the three backends that
Airglow uses for sensors, fan control and lighting, so you no longer have to start
LibreHardwareMonitor or OpenRGB by hand.

This guide covers what the installer does, what starts at sign-in, the portable/in-app
setup, repair and uninstall, and what to do when something goes wrong. For the download
page see [airglowrgb.com/download](https://airglowrgb.com/download/).

## What you get

| Component | Version | What Airglow uses it for | License |
| --- | --- | --- | --- |
| Airglow | 3.1.2 | The app, tray icon, lighting, fan curves and automations | MIT |
| LibreHardwareMonitor | 0.9.6 | 200+ sensors, motherboard and cooler fan channels, fan duty write-back over its loopback web server (`127.0.0.1:8085`) | MPL-2.0 |
| PawnIO | 2.2.0 | Kernel driver that LibreHardwareMonitor and OpenRGB use for low-level hardware access | GPL-2.0-or-later with the PawnIO special exception (official signed `PawnIO_setup.exe` redistributed unmodified) |
| OpenRGB | 1.1 | GPU, RAM, keyboard and other RGB devices over its loopback SDK server (`127.0.0.1:6742`) | GPL-2.0-or-later (the archive also bundles Qt 6.8.3 under LGPL-3.0 and other components) |
| Microsoft Visual C++ runtime | 14.52.37025 | OpenRGB needs it (14.44 or newer). Installed only when it is missing or older | Microsoft license terms (official signed `vc_redist.x64.exe` redistributed unmodified) |

Direct USB lighting for supported NZXT and ASUS Aura controllers still works inside
Airglow without any backend. The bundled backends add sensors and fan headers
(LibreHardwareMonitor) and OpenRGB-supported lighting (OpenRGB).

The backends are **unmodified upstream releases**. Airglow does not patch or recompile
them, and it only configures LibreHardwareMonitor's own config file. Versions, hashes,
source links and the full list of bundled components are in
[THIRD_PARTY_NOTICES.md](https://github.com/Heavenlystorm/airglow/blob/main/THIRD_PARTY_NOTICES.md) and
[`licenses/`](https://github.com/Heavenlystorm/airglow/tree/main/licenses). Copies of both
also sit next to this guide in the app folder.

## Download options

All files are on the [latest release page](https://github.com/Heavenlystorm/airglow/releases/latest).

| Asset | What it is |
| --- | --- |
| `Airglow-Setup-windows-x64.exe` | **Recommended (stable name).** One-click full installer for the latest release: Airglow + LibreHardwareMonitor 0.9.6 + PawnIO 2.2.0 + OpenRGB 1.1 + Microsoft Visual C++ runtime 14.52.37025 (when needed). Identical binary to the versioned installer below, published under a fixed name so `/releases/latest/download/` links stay valid across releases. |
| `Airglow-Setup-3.1.2-windows-x64.exe` | Versioned copy of the same 3.1.2 full installer. |
| `Airglow-Helper-windows-x64.zip` | Helper pack for portable Airglow (about 51 MB). The in-app setup downloads this fixed-name pack for its own release (falling back to the latest release); you can also download it by hand for offline or manual setup. |
| `Airglow.exe` | Standalone portable executable. |
| `Airglow-3.1.2-windows-x64-portable.zip` | Portable archive with `Airglow.exe`, `airglow.ico`, `README.md`, `LICENSE`, `FULL_INSTALL.md`, `THIRD_PARTY_NOTICES.md` and `licenses/`. |
| `SHA256SUMS.txt` | SHA-256 checksums for all release assets. |

To check a download in PowerShell:

```powershell
Get-FileHash .\Airglow-Setup-windows-x64.exe -Algorithm SHA256
```

Compare the result with the line for that file in `SHA256SUMS.txt`. Releases also include GitHub Actions build provenance attestations you can verify with `gh attestation verify .\Airglow-Setup-windows-x64.exe --owner Heavenlystorm`. The setup helper also checks the bundled payloads against the hashes pinned in `payload.lock.json` (compiled into `AirglowSetup.exe`) before it installs anything.

Airglow is not code-signed yet, so Windows SmartScreen may warn about an unrecognized
app. The release binaries are built by GitHub Actions from the MIT-licensed repository;
verify the hash or attestation above, then choose **More info → Run anyway** if you trust the download.
See [the Windows warning note](https://airglowrgb.com/download/#windows-warning).

## What the installer does

1. **Installs Airglow per user.** The app goes into `%LOCALAPPDATA%\Programs\Airglow`
   with a Start Menu folder (**Airglow**, **Full install guide**, **Uninstall Airglow**).
   This part does not need administrator rights. To keep setup streamlined, the installer
   skips the Welcome, folder and Tasks pages (showing only the single **Ready to Install →
   Install** screen): on a fresh install it enables starting Airglow in the tray at sign-in
   automatically (you can toggle that anytime under **Settings → General**, or pass
   `/NOAUTOSTART` to the installer; pass `/DESKTOPICON` if you want a desktop shortcut). On
   upgrades where you previously turned off autostart in Settings, your choice is kept. The
   installer also places `README.md`, `LICENSE`, `FULL_INSTALL.md`, `THIRD_PARTY_NOTICES.md`
   and `licenses\` in the app folder.
2. **Asks for administrator rights once.** After copying the app, the installer launches
   `AirglowSetup.exe`, which shows a single UAC prompt for the backend setup: installing
   the PawnIO driver, unpacking the managed backend into `%ProgramFiles%`, and
   registering the sign-in tasks. If you decline, Airglow is still installed; the finish
   page tells you to open **Settings → Sensors and devices** and click **Install
   everything** (or **Repair full install**, if shown) when you are ready.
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
7. **Registers two sign-in tasks** for the account that started setup:
   `Airglow Sensors` and `Airglow OpenRGB`.
8. **Turns off other copies' autostart entries.** If another LibreHardwareMonitor or
   OpenRGB is set to start with Windows (its own sign-in task, a Run entry or a Startup
   folder shortcut), setup turns that entry off so the two copies don't fight over the
   same ports and hardware. See
   [I already run LibreHardwareMonitor or OpenRGB myself](#i-already-run-librehardwaremonitor-or-openrgb-myself).
9. **Starts both backends and checks them.** Setup waits for LibreHardwareMonitor's web
   server on `127.0.0.1:8085` and OpenRGB's SDK server on `127.0.0.1:6742`, and reports
   whether each one came up.
10. **Writes the setup records** described under [Where things go](#where-things-go).
    If PawnIO or the Visual C++ runtime needs a restart to finish, setup says so and you
    should reboot before expecting full sensor, fan and lighting access.

The installer's finish page lists anything setup wants you to know, such as an entry it
turned off or a backend that did not start, and only says everything is running when
there is nothing to report.

When you install 3.1.2 over Airglow 1.x, the old "Airglow 1.x" entry in **Installed
apps** and the old app's start-with-Windows entry are removed, because they only point at
the old copy. The old files in `%LOCALAPPDATA%\Airglow` are left in place, and the 1.x
`Airglow - OpenRGB` sign-in task is turned off like any other copy's entry.

The helper and payloads are installed into the app folder as `AirglowSetup.exe` and
`backend\payload\`, which is what lets the installed app re-run setup and repair without
downloading anything when the bundled helper matches the app version. (After an app
update, the card may fetch the matching helper pack for the new version.)

If the backend setup fails for another reason, the installer's finish page points you to
`%LOCALAPPDATA%\Airglow\setup.log` and tells you to use **Install everything** or
**Repair full install** in the app under **Settings → Sensors and devices**. When backend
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
| `Airglow OpenRGB` | Installing account, highest available privileges | Runs `OpenRGB.exe --server --server-host 127.0.0.1 --server-port 6742 --noautoconnect` at sign-in. |
| `%ProgramFiles%\Airglow\Backend` | Machine-wide, admin-owned | The elevated tasks run binaries from here, not from a user-writable folder. |

## What starts at sign-in

- **Airglow** — enabled at sign-in by default on fresh installs (pass `/NOAUTOSTART` to
  skip), or toggle **Launch Airglow automatically with Windows** under **Settings →
  General**. It starts in the tray.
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

Other copies of LibreHardwareMonitor or OpenRGB that were set to start with Windows are
turned off during setup, so only the managed copies start. The list of what was turned
off is kept in `%ProgramFiles%\Airglow\Backend\backend.json`
(`disabled_autostarts`), and the uninstaller turns each entry back on.

## Installing step by step

1. Download `Airglow-Setup-windows-x64.exe` (or `Airglow-Setup-3.1.2-windows-x64.exe`) and
   run it. If SmartScreen warns, verify the SHA-256 or build provenance and choose **More
   info → Run anyway**. If Airglow is already running, the installer stops it before
   replacing files, so you do not need to close it first.
2. Click **Install** on the Ready to Install screen (Welcome, folder and Tasks pages are
   skipped; sign-in autostart is enabled by default on fresh installs and can be changed
   under **Settings → General**).
3. Approve the UAC prompt for the backend setup. If setup needs to install PawnIO or the
   Visual C++ runtime, those installers run silently. If you decline the prompt, the app is
   installed but the backend is not; you can run **Install everything** from the app later.
4. Wait for setup to finish. It verifies the payload hashes, installs the driver and
   backends, registers the tasks and checks both loopback servers.
5. If setup says a restart is needed for PawnIO or the Visual C++ runtime, restart Windows.
6. Otherwise, Airglow launches automatically when setup finishes cleanly (or open it from
   the Start Menu or the tray). Sensors and OpenRGB-supported devices should appear without
   extra setup, and on the **Fans** page you can click **Enable Airglow curve** to switch
   motherboard fan headers from BIOS Auto while leaving AIO pumps safely on Auto.

You can change the LHM and OpenRGB endpoints under **Settings → Sensors and devices**.
The managed backend uses the default `http://127.0.0.1:8085` and `127.0.0.1:6742`.

## Portable Airglow and in-app setup

Portable copies (`Airglow.exe` or the portable zip) do not include the backends. You can
still get the same managed backend without leaving the app. Open **Settings → Sensors and
devices** and find the **Full install** card. The primary button follows the state of the
backend:

| Button | When it is shown | What the helper does |
| --- | --- | --- |
| **Install everything** | No managed backend is installed. | Installs the bundled LibreHardwareMonitor, PawnIO and OpenRGB copies into Program Files and starts them at sign-in. |
| **Repair full install** | A backend install or manifest exists. | Reinstalls the managed copies and restarts the sign-in tasks. |
| **Update backend** | A backend is installed and its helper is older than the running Airglow version. | Updates the managed copies to the current bundled versions and restarts the sign-in tasks. |

The **Full install** card also has **Check again** to refresh the state, and shows a
headline such as **Not set up yet**, **Partially set up**, **Backend update available**,
**Restart Windows to finish**, **Installed — sensors offline**, **Installed — OpenRGB
offline** or **Full install ready**. On the **Fans** page, when LibreHardwareMonitor is
not connected, the one-click button is **Set up automatically**; it starts the same
setup, and the **Sensors & devices** button next to it jumps to this card.

The shared flow is:

1. Click **Install everything** (or **Repair full install** / **Update backend**).
2. If a current helper is bundled with the app (an installed copy) or already unpacked,
   Airglow uses it immediately. Otherwise, Airglow downloads
   `Airglow-Helper-windows-x64.zip` and `SHA256SUMS.txt` from the GitHub release for its
   own version (`v3.1.2`), falling back to the latest release if that tag is not
   available, verifies the zip's SHA-256, and caches the ~51 MB pack in
   `%LOCALAPPDATA%\Airglow\setup-cache\`.
3. Airglow unpacks the helper pack to `%LOCALAPPDATA%\Airglow\helper-pack\extracted` and
   runs `AirglowSetup.exe --install` with a UAC prompt once.
4. The helper installs the driver, the backends and the sign-in tasks exactly as the
   installer does, then Airglow shows the result.

The helper pack keeps a fixed, versionless name so every release can publish a new pack
at the same URL. Airglow prefers the pack for its own release, so a self-updated app does
not fetch an older backend; the latest release is the fallback, and if the network is
unavailable Airglow falls back to an existing helper so a broken install can still be
repaired. A cached pack is reused when it matches the current helper; delete
`%LOCALAPPDATA%\Airglow\setup-cache\Airglow-Helper-windows-x64.zip` to force a fresh
download.

### Manual and offline setup

For a machine without internet access, download `Airglow-Helper-windows-x64.zip` and
`SHA256SUMS.txt` on another PC, copy them over, verify the hash, then unzip the pack.
The pack contains `AirglowSetup.exe`, a `payload/` folder, `LICENSE`,
`THIRD_PARTY_NOTICES.md`, `licenses/` and this guide. From a prompt in the unpacked
folder:

```powershell
# Optional dry run: verify payloads and extract them + config/manifest into a temp folder
# (does not install PawnIO or touch tasks, running processes or Program Files)
.\AirglowSetup.exe --install --dry-run --no-elevate --backend-dir "$env:TEMP\airglow-dry-run"

# Real install of the managed backend and sign-in tasks (prompts for UAC once if not already elevated)
.\AirglowSetup.exe --install
```

Pass `--backend-dir` to a temporary directory when testing with `--dry-run`; without it,
`--dry-run` still extracts LibreHardwareMonitor and OpenRGB and writes `backend.json`
into the default `--backend-dir` (`%ProgramFiles%\Airglow\Backend`).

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

**Settings → Sensors and devices** → **Full install** shows the managed backend state:
the headline (**Not set up yet**, **Partially set up**, **Full install ready**, **Backend
update available**, **Restart Windows to finish**, **Installed — sensors offline** or
**Installed — OpenRGB offline**), four status rows (**Sensors & fan control** covering
LibreHardwareMonitor and PawnIO, **OpenRGB bridge**, **Sign-in tasks**, and **Setup
helper**), the backend folder path, and (after a run or on error) the setup result, any
warnings, and the setup log path on errors. **Check again** reloads it and triggers a
hardware rescan. **Devices** shows the live sensors and OpenRGB controllers once the
backends are reachable.

If the backend is missing, click **Install everything**; if a backend is already
installed, **Repair full install** reinstalls the managed copies and restarts the tasks;
when the installed helper is older than the app, use **Update backend**. All of them are
safe to re-run.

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

- **Installed copy:** run the installer again, or use **Install everything** / **Repair
  full install** (or **Update backend** after an app update) in the app.
- **Portable copy:** use **Install everything** / **Repair full install** again.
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

Use **Start Menu → Airglow → Uninstall Airglow**, or **Settings → Apps → Installed apps →
Airglow → Uninstall** (**Apps & features** on Windows 10). The uninstaller first stops
Airglow, the two sign-in tasks and the managed backend processes, then removes:

- the Airglow app folder and its Start Menu folder (**Airglow**, **Full install guide**,
  **Uninstall Airglow**),
- the desktop shortcut, if you created one,
- the start-with-Windows entries (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Airglow`
  and its `StartupApproved\Run\Airglow` override),
- the `Airglow Sensors` and `Airglow OpenRGB` scheduled tasks,
- `%ProgramFiles%\Airglow\Backend` (both backends and the manifest, plus the empty
  `%ProgramFiles%\Airglow` parent folder).

It also turns back on any start-with-Windows entries of other LibreHardwareMonitor or
OpenRGB copies that setup turned off. An entry you changed yourself in the meantime is
left as you set it, and one that no longer exists is skipped.

Because the sign-in tasks and the managed backend are machine-wide, the uninstaller asks
for administrator rights once (UAC) before deleting app files. If you decline that prompt
or the elevated cleanup fails, the uninstaller lets you retry or aborts cleanly without
removing Airglow or its uninstaller (`unins000.exe`), so you can try again later. You can
also remove the backend directly from an elevated prompt with
`AirglowSetup.exe --uninstall`.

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

On some systems the PawnIO driver needs a reboot before it can be used, and the Visual
C++ runtime can need one when its old files were in use. Setup detects the installer's
"reboot required" result, says which one asks for the restart, sets
`"reboot_required": true` in `setup-result.json`, and exits with code `3010`. The install is still successful (`"ok": true`); restart Windows, then check
**Settings → Sensors and devices** and the **Fans** page. If sensors or fan headers are
still missing after the reboot, re-run setup.

### SmartScreen or "Windows protected your PC"

`Airglow.exe`, the installer and the helper are not code-signed yet. Verify the file's
SHA-256 against `SHA256SUMS.txt`, then choose **More info → Run anyway**. Do not bypass
the warning for a file whose hash you have not checked.

### I already run LibreHardwareMonitor or OpenRGB myself

- Setup stops running `LibreHardwareMonitor.exe` and `OpenRGB.exe` processes so the
  managed files and loopback ports are free. It does not delete or modify a separate
  LHM/OpenRGB installation that lives elsewhere.
- If your copy starts with Windows, setup turns that off so it doesn't start next to the
  managed copy after a restart. This covers sign-in tasks (LibreHardwareMonitor's own
  "Run on Windows startup" and the `Airglow - OpenRGB` task from Airglow 1.x), Run
  registry entries, and Startup folder shortcuts (OpenRGB's own "Start at login").
  Nothing is deleted. Tasks are disabled in Task Scheduler, and the other entries are
  switched off the same way **Task Manager → Startup apps** does it. The finish page and
  the **Full install** card list each one.
- To turn one back on by hand, enable it in **Task Manager → Startup apps** or in **Task
  Scheduler**. Uninstalling Airglow turns them all back on. To keep setup away from your
  own copies, run `AirglowSetup.exe --install --no-stop-existing`, but then both copies
  can start at sign-in.
- Airglow talks to the managed backend on `127.0.0.1:8085` and `127.0.0.1:6742`. If your
  own copy occupies either port, close it or let setup stop it; the managed backend uses
  those defaults.
- An older managed backend is replaced in place. Its `LibreHardwareMonitor.config`
  (including any Basic Auth settings) is preserved.
- An existing PawnIO 2.2.0 or newer is detected and left alone; older versions are
  upgraded.
- If you want Airglow to use a different LHM or OpenRGB endpoint, set it under
  **Settings → Sensors and devices**. The managed backend itself always uses `8085` and
  `6742`.

### "MSVCP140.dll was not found" or OpenRGB stays off

OpenRGB needs the Microsoft Visual C++ runtime 14.44 or newer. Setup installs it when it
is missing, but if Windows Update or another installer was busy, or the install was
blocked, the finish page says the runtime could not be installed and OpenRGB is left
off. Restart Windows if setup asked for it, then click **Repair full install** under
**Settings → Sensors and devices**. If it still fails, install the latest x64
redistributable from Microsoft's
[Visual C++ Redistributable downloads](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist)
page and click **Repair full install** again. The runtime log is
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

1. Check that the `Airglow OpenRGB` task exists and that port `6742` is listening on
   `127.0.0.1`.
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
  `8085`. Optional HTTP Basic Auth can be enabled and configured through
  `%APPDATA%\Airglow-rs\lhm-auth.json`; the setup helper preserves existing LHM
  authentication settings when it merges `LibreHardwareMonitor.config`.
- OpenRGB runs as `OpenRGB.exe --server --server-host 127.0.0.1 --server-port 6742
  --noautoconnect`, so its SDK server is bound to loopback and, per OpenRGB's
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

Later versions can be installed from **Settings → Updates and about**. The in-app updater
replaces `Airglow.exe` only. After a self-update, **Settings → Sensors and devices** →
**Full install** shows **Update backend**: it downloads the helper pack for the app's own
release (falling back to the latest release), verifies its SHA-256, and refreshes the
managed backend to the current bundled versions. Running the new installer also
refreshes everything. If the network is unavailable, Airglow falls back to an existing
helper so it can still repair an install, and the helper pack keeps a fixed name so each
release can publish a new pack at the same URL.

## Advanced: helper command line

`AirglowSetup.exe` is both the installer's backend helper and the helper that portable
Airglow downloads.

| Command | What it does |
| --- | --- |
| `--install` | Verify payloads, install PawnIO if needed, unpack backends, register tasks, start and verify them. Elevates via UAC unless already elevated. |
| `--uninstall` | Stop and remove both tasks and the backend folder. Leaves PawnIO installed unless `--remove-pawnio` is given. |
| `--uninstall --remove-pawnio` | Also uninstall the PawnIO driver. |
| `--status` | Print and write a JSON status snapshot; does not change anything. |
| `--stop-app` | Stop Airglow processes in the app folder (used by the installer before updating files). |
| `--install --dry-run` | Verify payloads, extract LHM/OpenRGB and write `LibreHardwareMonitor.config` + `backend.json` into `--backend-dir` without installing PawnIO or touching tasks, processes or ports. Pass `--backend-dir "$env:TEMP\airglow-dry-run"` to avoid overwriting `%ProgramFiles%\Airglow\Backend`. |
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

**Website & guides:** [airglowrgb.com](https://airglowrgb.com/) · [Download](https://airglowrgb.com/download/) · [Release notes for 3.1.2](https://github.com/Heavenlystorm/airglow/releases/tag/v3.1.2) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
