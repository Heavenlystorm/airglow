<div align="center">

<img src="docs/assets/airglow-mark.svg" alt="Airglow logo" width="84" height="84" />

<h1>Airglow</h1>

<p><strong>Your lights, your fans, your kind of setup — rebuilt from the ground up in native Rust.</strong></p>

<p>Open-source RGB lighting, fan curve control, and hardware telemetry for Windows, powered by <strong>Iced 0.14</strong> (<code>wgpu</code>) and Tauri's standalone OS tray crates (<code>tray-icon</code> + <code>muda</code>) — zero WebView2, zero Electron.</p>

<p>
  <a href="https://github.com/Heavenlystorm/airglow/releases/latest">
    <img src="https://img.shields.io/github/v/release/Heavenlystorm/airglow?style=flat-square&label=Release&color=FFC38B&labelColor=221D30" alt="Latest Release" />
  </a>
  <a href="https://github.com/Heavenlystorm/airglow/actions/workflows/ci.yml">
    <img src="https://img.shields.io/github/actions/workflow/status/Heavenlystorm/airglow/ci.yml?branch=main&style=flat-square&label=CI&color=A5DECE&labelColor=221D30" alt="CI Status" />
  </a>
  <a href="https://github.com/Heavenlystorm/airglow/releases">
    <img src="https://img.shields.io/github/downloads/Heavenlystorm/airglow/total?style=flat-square&label=Downloads&color=F48FB1&labelColor=221D30" alt="Total Downloads" />
  </a>
  <img src="https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-6BCBF7?style=flat-square&labelColor=221D30" alt="Windows 10 / 11 x64" />
  <img src="https://img.shields.io/badge/Rust-Iced%200.14%20(wgpu)-E2D4DF?style=flat-square&labelColor=221D30" alt="Rust Iced 0.14 wgpu" />
  <a href="LICENSE">
    <img src="https://img.shields.io/github/license/Heavenlystorm/airglow?style=flat-square&label=License&color=A5DECE&labelColor=221D30" alt="MIT License" />
  </a>
</p>

<p>
  <a href="https://github.com/Heavenlystorm/airglow/releases/latest"><strong>Download Latest</strong></a>
  &nbsp;·&nbsp;
  <a href="https://airglowrgb.com/">Website</a>
  &nbsp;·&nbsp;
  <a href="docs/RELEASE_NOTES_v3.1.1.md">Release Notes</a>
  &nbsp;·&nbsp;
  <a href="docs/FULL_INSTALL.md">Full Install</a>
  &nbsp;·&nbsp;
  <a href="#keyboard-shortcuts">Shortcuts</a>
  &nbsp;·&nbsp;
  <a href="#building-from-source-windows">Build from Source</a>
</p>

<br />

<img src="docs/screenshots/overview.png" alt="Airglow 2.8.0 Overview in the Nightlight design on the author's PC: the lighting canvas glowing pink with the Gradient effect across 12 zones, live processor and graphics temperature and load graphs, CPU and GPU power, the Tuned case-fan curve at 20 %, memory and drive readings" width="100%" />

<sub>The Overview on my PC, running the Gradient effect. The case fans are on the Tuned curve at 20 %.</sub>

</div>

<br />

<div align="center">

| Cold start | Lighting running | Idle in the tray | Download |
| :---: | :---: | :---: | :---: |
| **`~600–700 ms`** | **`~1% CPU`** *(236 LEDs at 30 FPS)* | **`~0.23% CPU`** | **`~59 MB setup`** / **`~24 MB .exe`** |

</div>

<br />

Airglow is a Windows app for RGB lighting and fan control. It runs from the tray and drives NZXT and ASUS Aura controllers directly over USB. Other devices, like my GPU and keyboard, go through OpenRGB, and temperatures and fan control come from LibreHardwareMonitor. Since 3.0.0 the full installer sets those up for you, though you can still run them yourself. It's free, MIT licensed and doesn't need an account.

---

## What's new in 3.1.1

3.1.1 is a comprehensive safety, reliability, and usability hardening release across `airglow-core`, `airglow-setup`, `airglow-ui`, and the installer. It fixes multi-GPU / dual-CCD / multi-NVMe thermal rank-tie selection for fan curves and the `95 °C` / `108 °C` emergency ceiling, ensures graceful BIOS and NZXT fan handover before stopping processes or showing crash dialogs, hardens Windows sleep/resume, LibreHardwareMonitor quick-restart and `TempSource::Liquid` fan control, fixes a Windows 10 hidden-overflow tray registration check (`Shell_NotifyIconW(NIM_MODIFY)`) and **Remove backend** UX, eliminates a UTF-8 diagnostics-scrubbing panic on non-ASCII accounts, handles international RPM/decimal locales and `\uXXXX` JSON escapes in `FastLhmParser`, prevents WASAPI buffer over-reads and FFT `INFINITY`/`NaN` auto-gain lockups, adds Windows 11 Dynamic Lighting conflict detection plus touch and keyboard accessibility across toggles and canvases, and hardens Entra ID / AD standard-user preflights, VC++ exit code `350` handling, pre-release helper version checks, and UAC-assisted `Program Files` self-updates.

[Release notes for 3.1.1](docs/RELEASE_NOTES_v3.1.1.md) · [Full install guide](docs/FULL_INSTALL.md) · [Download](https://github.com/Heavenlystorm/airglow/releases/latest)

### 3.1.0

3.1.0 is a major performance, clean-Windows compatibility, and reliability release across `airglow-core`, `airglow-setup`, and `airglow-ui`. Effect rendering is **3.4x faster** overall (up to **9.2x** on Aurora, **6.1x** on Heatmap, **3.5x** on Studio, and **8x–9x** on LED matrix geometry), UI tab switching is **321x faster** with zero allocations, stage smoothing and palette search are **3.5x–6.4x faster**, AVX2+FMA backdrops are **2x+ faster**, every view allocates **11%–13% less** per frame, and startup defers backend disk/registry probing off the UI boot path. On clean Windows 10/11 machines (including VMs, RDP sessions, and non-DX12 GPUs), Airglow now probes DXGI/D3D12 at startup and automatically falls back to `tiny-skia` software rendering, forwards the pre-elevation user SID (`--user-sid`) for Entra ID / AzureAD and non-ASCII accounts, verifies `.NET Framework 4.7.2+` before installing LibreHardwareMonitor, adds an in-app **Remove backend** action, and fixes over a dozen latent UI, setup, and core bugs.

[Release notes for 3.1.0](docs/RELEASE_NOTES_v3.1.0.md)

<details>
<summary>Earlier releases</summary>

<br />

| Version | Main change |
| --- | --- |
| [3.0.3](docs/RELEASE_NOTES_v3.0.3.md) | Command Palette UTF-8 fix, NZXT/LHM/OpenRGB hardening, updater & setup rollback security |
| [3.0.2](docs/RELEASE_NOTES_v3.0.2.md) | Fix DX12 cross-adapter leak (#21), HID/LHM/OpenRGB hardening and UI/setup fixes |
| [3.0.1](docs/RELEASE_NOTES_v3.0.1.md) | Visual C++ runtime install, competing autostart preservation, streamlined installer and one-click fan curve banner |
| [3.0.0](docs/RELEASE_NOTES_v3.0.0.md) | One-click full installer and managed LibreHardwareMonitor, PawnIO and OpenRGB backend tasks |
| [2.10.0](docs/RELEASE_NOTES_v2.10.0.md) | Clean-machine install, auto zones, fan safety and HiDPI fixes |
| [2.9.5](docs/RELEASE_NOTES_v2.9.5.md) | No window flash when opening maximized from the tray |
| [2.9.4](docs/RELEASE_NOTES_v2.9.4.md) | Only one window opens from the tray |
| [2.9.3](docs/RELEASE_NOTES_v2.9.3.md) | Dismiss button per app on the other RGB software warning |
| [2.9.2](docs/RELEASE_NOTES_v2.9.2.md) | Far fewer OpenRGB updates when lights move slowly |
| [2.9.1](docs/RELEASE_NOTES_v2.9.1.md) | The window no longer trails behind the mouse when you drag it |
| [2.9.0](docs/RELEASE_NOTES_v2.9.0.md) | About half the memory in the tray, Eco mode keeps every tab at 15 FPS |
| [2.8.0](docs/RELEASE_NOTES_v2.8.0.md) | Fan auto-tune on the Fans page |
| [2.7.1](docs/RELEASE_NOTES_v2.7.1.md) | Screen ambience moved to its own thread; a config with one bad setting is repaired instead of reset |
| [2.7.0](docs/RELEASE_NOTES_v2.7.0.md) | Softer, diffused LEDs on the lighting canvas, smoother animation, more fan and config safety checks |
| [2.6.2](docs/RELEASE_NOTES_v2.6.2.md) | Fans keep their speed when sensors drop out; the 90 °C override also covers hub fans |
| [2.6.1](docs/RELEASE_NOTES_v2.6.1.md) | Correct colour order on NZXT hubs; zones matched by id |
| [2.6.0](docs/RELEASE_NOTES_v2.6.0.md) | Four long Lighting Journeys and the localhost API |
| [2.5.1](docs/RELEASE_NOTES_v2.5.1.md), [2.5.0](docs/RELEASE_NOTES_v2.5.0.md) | Aurora design, Geist font, animations |
| [2.4.0](docs/RELEASE_NOTES_v2.4.0.md) | Nightlight design and the grouped sidebar |
| [2.3.0](docs/RELEASE_NOTES_v2.3.0.md) | Lower GPU, CPU and memory use |
| [2.2.0](docs/RELEASE_NOTES_v2.2.0.md) to [2.2.3](docs/RELEASE_NOTES_v2.2.3.md) | Low-GPU Overview, tray fixes, global hotkeys, updater fixes |
| [2.1.0](docs/RELEASE_NOTES_v2.1.0.md) | HiDPI scaling, drag-and-drop Overview, Theater mode, built-in updater |
| [2.0.0](docs/RELEASE_NOTES_v2.0.0.md) | Rewritten in Rust |

</details>

---

## Screenshots

These are all from my own PC, taken with the 2.8.0 release: Ryzen 7 9800X3D, RTX 5080, an NZXT Control Hub and an ASUS Aura controller on USB, and a Keychron K2 HE through OpenRGB. I use the Nightlight design, which takes its accent colour from whatever the lights are showing. My lights are pink at the moment, so the app is too.

### Lighting

<a href="docs/screenshots/lighting.png"><img src="docs/screenshots/lighting.png" alt="Airglow Lighting page: the rig stage with 12 zones and 236 LEDs at 30 FPS, a zone filter bar, 20 effect tiles with Gradient selected, saved profiles, and a colour wheel with primary and secondary colours, speed, direction and brightness" width="100%" /></a>

There are 20 effects. Most of them are the usual ones (solid, breathing, rainbow wave, gradient, comet). Screen ambience copies the colours on your monitor to the case, the two music effects react to whatever is playing, and the four Lighting Journeys are long scenes of about three and a half minutes each. The bar above the stage picks which zones an effect goes to, and switching effects fades over 350 ms.

### Fans

<a href="docs/screenshots/fans.png"><img src="docs/screenshots/fans.png" alt="Airglow Fans page: the Tuned fan curve holding 20 % up to 60 °C and rising to 100 % near 80 °C over cool, nominal, warm and critical bands, seven Nuvoton fan channels, Ryzen 7 9800X3D, RTX 5080 and system power readings, the auto-tune card, thermal recorder and noise and safety settings" width="100%" /></a>

My fans run the curve auto-tune gave me: 20 % until the hotter of CPU and GPU reaches 60 °C, then up to 100 % by about 80 °C. You can drag points, double-click to add one and right-click to remove one. The curve can follow the CPU, the GPU, the coolant or whichever of CPU and GPU is hotter. A dead band (2 °C here) stops the fans from speeding up and slowing down every few seconds. Fans never go below 20 %, all of them go to full speed above 90 °C, and the recorder at the bottom saves temperatures and fan speeds to CSV.

<table>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/screenshots/studio.png"><img src="docs/screenshots/studio.png" alt="Airglow Studio: the Kiln Ember look built from a Gradient layer and a Breathing layer in Screen blend mode, with a real-rig preview, blend modes, colour wheel, speed and music reactivity sliders and curated colour palettes" width="100%" /></a>
      <h3>Studio</h3>
      <p>For making your own effects out of layers. This one is Kiln Ember, a gradient with a breathing layer blended over it at 38&nbsp;%. Some layers react to music. The preview uses your real zone layout, and nothing changes on the lights until you press <strong>Use on my lights</strong>.</p>
    </td>
    <td width="50%" valign="top">
      <a href="docs/screenshots/devices.png"><img src="docs/screenshots/devices.png" alt="Airglow Devices page: two USB controllers (ASUS AURA LED Controller and NZXT Control Hub), two OpenRGB controllers (Gigabyte GeForce RTX 5080 and Keychron K2 HE), 236 LEDs, 227 live sensors, the zone list with colour order and identify buttons, and the conflict guard showing all clear" width="100%" /></a>
      <h3>Devices</h3>
      <p>Everything Airglow found on my PC: two controllers on USB, two devices through OpenRGB, 236 LEDs and 227 sensors. Each zone has a colour-order setting and an Identify button that flashes red, green, blue and white, which helps when you don't know which header is which. The box at the bottom warns you if iCUE, Armoury Crate, SignalRGB or NZXT CAM is running and would fight Airglow for the same hardware.</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/screenshots/automations.png"><img src="docs/screenshots/automations.png" alt="Airglow Automations page: recipe cards for Sunset dim, Gaming boost, Quiet when idle and Thermal boost, three prioritised rules, a new-rule builder and the live status panel" width="100%" /></a>
      <h3>Automations</h3>
      <p>Rules that change things for you. I have three set up, switched off at the moment: lights off from 23:00 to 07:00, the Gaming profile while Cyberpunk 2077 is running, and Performance fans above 80&nbsp;°C. Rules can react to the time, a running program, idle time, a locked screen or a temperature. When a rule stops matching, your previous settings come back.</p>
    </td>
    <td width="50%" valign="top">
      <a href="docs/screenshots/settings.png"><img src="docs/screenshots/settings.png" alt="Airglow Settings, Appearance section: Nightlight design in use with the accent matching the lights, saved looks, interface scale, motion, UI frame rate, rig style and the design gallery" width="100%" /></a>
      <h3>Appearance</h3>
      <p>There are 15 designs. New installs start on Aurora, which puts frosted panels over a glow in the colour of your lights. You can also pick your own accent colour, save combinations you like, change the interface scale, turn animations down or off, and limit the window to 15, 30 or 60 FPS.</p>
    </td>
  </tr>
</table>

<table>
  <tr>
    <td width="36%" valign="top">
      <a href="docs/screenshots/compact.png"><img src="docs/screenshots/compact.png" alt="Airglow compact window: a small rig preview, Gradient brightness at 100 %, profile buttons, fan presets with Tuned selected, a sleep timer and live power of 154 W" width="100%" /></a>
    </td>
    <td width="64%" valign="top">
      <h3>Compact window</h3>
      <p><code>Ctrl+M</code> shrinks the main window to this 430×404 one, and pressing it again brings the full window back. It has brightness, your profiles, fan presets, a sleep timer and the current power draw.</p>
      <p>Closing the window leaves Airglow running in the tray by default. The tray menu has profiles, effects, brightness and fan curves too.</p>
    </td>
  </tr>
</table>

---

## Features

### Lighting

- 20 effects: Solid, Breathing, Colour cycle, Rainbow wave, Gradient, Comet, Aurora, Firefly swarm, Meteor shower, Heat map, Temperature, Screen ambience, Music spectrum, Music pulse, Studio layers, Off, and the four Lighting Journeys (Celestial odyssey, Abyssal reef, Tempest nocturne, Solar genesis).
- Screen ambience captures the desktop with Win32 GDI. The music effects use WASAPI loopback and an FFT, so they work with any audio.
- Studio layers blend with Normal, Add, Screen or Multiply, with 30 steps of undo and a 24-band EQ view.
- Colour wheel, swatches, colour harmonies and saved profiles.

### Fans and sensors

- Fan control per channel through LibreHardwareMonitor, set to Curve, Steady or Auto. The full installer (or **Install everything**) sets up LibreHardwareMonitor and PawnIO for you.
- Curves can follow the CPU, the GPU, the coolant or the hotter of CPU and GPU, with 0 to 8 °C of hysteresis.
- Auto-tune, which stops at 85 °C or when a sensor is lost and always restores your curve.
- A 20 % minimum, full speed above 90 °C, fans that hold their speed if sensors disappear, and hub fans set to a safe speed when Airglow exits.
- Over 220 sensors you can search and pin to the Overview.
- A thermal recorder with CSV export.

### Hardware

- NZXT HUE 2 and Control Hub, and ASUS Aura, over USB HID without extra drivers. *(Note: NZXT RGB & Fan Controller revisions `0x2011`, `0x2019`, and `0x201F` support USB fan control only — their lighting uses a newer protocol outside HUE 2.)*
- Anything OpenRGB supports, through the OpenRGB SDK server — bundled and started at sign-in by the full installer.
- A check for other RGB software that would conflict.

### Everything else

- Overview tiles you can drag, resize from 1×1 to 4×3 and spread over several workspaces.
- Tray menu, global hotkeys (`Ctrl+Alt+Shift+L / P / A`), Theater mode (`Shift+F11`) and a command palette (`Ctrl+K`).
- Updates from GitHub releases (Stable or Beta), checked against `SHA256SUMS.txt` before they install.
- Rig backups as JSON, automatic import from Airglow 1.x, and a config file that gets repaired instead of reset when one setting can't be read.
- A localhost API for your own scripts (see [below](#localhost-api)).

<details>
<summary>All 15 designs</summary>

<br />

| Design | Look |
| --- | --- |
| **Aurora** (default) | Frosted glass over the glow of your rig |
| **Nightlight** | Ink-violet, lit by the colour of your rig |
| **Firefly** | Dusk plum, glowing lantern moth, apricot and mint |
| **Graphite** | Charcoal workshop, warm ivory and brass |
| **Paper** | Daylight paper and dark ink |
| **Midnight** | Deep navy and azure |
| **Kiln** | Near-black studio and ember orange |
| **Lumen** | Violet-black and blueprint brass |
| **Neon** | Deep indigo and magenta |
| **Spore** | Warm espresso and oyster pink |
| **Amber CRT** | Warm amber phosphor CRT |
| **ASCII** | P1 phosphor serial console |
| **Rim** | Warm black hairlines with corner ticks |
| **Darkroom** | Print-black with amber safelight |
| **High contrast** | Pure black, white and signal yellow |

</details>

---

## Getting started

1. **Recommended: run the full installer.** Download `Airglow-Setup-windows-x64.exe` (or `Airglow-Setup-3.1.1-windows-x64.exe`) from the [latest release](https://github.com/Heavenlystorm/airglow/releases/latest). It installs Airglow for your account in `%LOCALAPPDATA%\Programs\Airglow` with a Start Menu folder and a Full install guide shortcut, skips the Welcome, folder and Tasks pages (going straight to Ready to Install), enables starting with Windows by default (toggleable in **Settings → General**, or pass `/NOAUTOSTART` / `/DESKTOPICON` to the installer), then asks for administrator rights once (UAC) to install PawnIO 2.2.0 and unpack LibreHardwareMonitor 0.9.6 and OpenRGB 1.1 into `%ProgramFiles%\Airglow\Backend` (plus Microsoft's Visual C++ runtime 14.52.37025 if OpenRGB needs it). It also registers the `Airglow Sensors` and `Airglow OpenRGB` tasks so the backends start when you sign in, and launches Airglow automatically when setup finishes cleanly. Some systems need a reboot before PawnIO or the Visual C++ runtime works. The [Full install guide](docs/FULL_INSTALL.md) covers the details.
2. **Or use the portable exe (or Scoop).** Download `Airglow.exe` (also available as `Airglow-3.1.1-windows-x64-portable.zip`) and run it from any folder, or install via [Scoop](https://github.com/Heavenlystorm/scoop-airglow): `scoop bucket add airglow https://github.com/Heavenlystorm/scoop-airglow` then `scoop install airglow` (which avoids browser Mark-of-the-Web SmartScreen prompts). Direct USB lighting works right away. To add sensors, fan control and OpenRGB lighting, open **Settings → Sensors and devices** → **Full install** and click **Install everything** (on the **Fans** page, when the sensor backend isn't connected, the same action is **Set up automatically**): Airglow downloads the ~51 MB helper pack for its release (or the latest release as fallback), verifies its SHA-256, and runs the same elevated setup. Airglow itself needs no runtime; **Install everything** installs Microsoft's Visual C++ runtime if OpenRGB needs it. Settings are kept in `%APPDATA%\Airglow-rs\config.json`, and settings from Airglow 1.x are moved over the first time it starts.
3. **No manual backend setup.** You no longer need to start [LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor) as Administrator with its web server on, or start [OpenRGB](https://openrgb.org/) with its SDK server on; the installer and **Install everything** do both. If you prefer your own copies, point Airglow at them under **Settings → Sensors and devices** (LHM on port 8085; optional HTTP Basic Auth can be configured via `%APPDATA%\Airglow-rs\lhm-auth.json`; OpenRGB SDK on port 6742).
4. **Updates and uninstall.** Later versions can be installed from **Settings → Updates and about**. To remove Airglow, use **Start Menu → Airglow → Uninstall Airglow** (or Settings → Apps → Installed apps → Airglow → Uninstall); it removes the app, both sign-in tasks and the managed backend, and leaves the PawnIO driver installed by default because other tools can share it (see [Uninstall](docs/FULL_INSTALL.md#uninstall)). Windows may warn you on first run because the executables aren't signed yet; the website explains [why](https://airglowrgb.com/download/#windows-warning).

`SHA256SUMS.txt` on the release page covers every download if you want to check it, and releases include GitHub Actions build provenance attestations you can verify with `gh attestation verify <file> --owner Heavenlystorm`.

---

## Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| `1` – `7` / `Ctrl+1` – `Ctrl+7` | Switch pages |
| `Ctrl +` / `Ctrl -` | Make the interface bigger / smaller |
| `Ctrl + 0` | Reset the interface scale to Auto |
| `F11` | Fullscreen |
| `Shift + F11` | Theater mode |
| `Ctrl + M` | Compact window |
| `Ctrl + K` | Command palette |
| `Ctrl + B` | Show the full sidebar in narrow windows, or fold it to icons |
| `?` / `Ctrl + /` | List of shortcuts |
| `↑` / `↓` / `Enter` | Move through and run command palette items |
| `Ctrl + Z` / `Ctrl + Y` | Undo / redo in Studio |
| `Esc` | Close the open overlay |

---

<details>
<summary>Code layout</summary>

<br />

Three crates: `airglow-core` does the hardware, sensors, effects, fans and rules without any UI; `airglow-setup` is the full-install helper that installs and manages the bundled backends, sign-in tasks and driver; and `airglow-ui` is the Iced window and the tray.

```text
crates/
├── airglow-core/   # Headless hardware, sensor, lighting, fan & automation engine
│   └── src/
│       ├── lib.rs          # Core crate exports & shared types
│       ├── config.rs       # 15 design palettes, AppearanceConfig, Saved Looks, atomic JSON storage
│       ├── devices.rs      # Native USB HID (NZXT HUE 2 / ASUS Aura) packet builders & scanner
│       ├── openrgb.rs      # OpenRGB SDK TCP client & zone/matrix mapping
│       ├── geometry.rs     # 1.6 × 1.0 PC case zone layouts (Fans, Strip, Matrix)
│       ├── effects.rs      # 20 built-in effects, 10 Harmonies, Studio layer compositor & crossfader
│       ├── journeys.rs     # 4 multi-minute 5-act choreographed Lighting Journeys
│       ├── inputs.rs       # Native Win32 GDI Screen Ambience & WASAPI loopback audio FFT
│       ├── ipc.rs          # Authenticated loopback HTTP/1.1 JSON IPC server (127.0.0.1:17421)
│       ├── fans.rs         # Fan curve interpolation, hysteresis, safety floor & emergency override
│       ├── autotune.rs     # Fan auto-tune: RPM sweep, under-load knee search & Tuned curve
│       ├── lhm_control.rs  # LibreHardwareMonitor fan duty write-back
│       ├── sensors.rs      # LHM JSON telemetry, sysinfo CPU/RAM/app-resource metrics & demo fallback
│       ├── automations.rs  # Time, app, temperature & idle trigger rules engine
│       ├── cooling.rs      # Thermal session recorder
│       ├── engine.rs       # Non-blocking hardware & animation controller loop
│       ├── migrate.rs      # Automatic legacy Airglow config migrator
│       ├── setup.rs        # One-click setup: helper-pack download/verify, elevated install & backend state
│       ├── updates.rs      # GitHub Releases auto-updater with SHA-256 verification & self-swap
│       └── system.rs       # Win11 DWM titlebar tinting, autostart, RGB conflict detection & diagnostics
├── airglow-setup/  # Full-install helper: PawnIO driver, managed backends & sign-in tasks
│   └── src/
│       ├── lib.rs          # Shared constants, manifest & setup crate exports
│       ├── main.rs         # CLI entry, UAC self-elevation, --install / --uninstall / --status
│       ├── args.rs         # Hand-rolled CLI option & component list parser
│       ├── install.rs      # Verify, extract, register tasks, start & probe the loopback backends
│       ├── payload.rs      # payload.lock.json pins compiled in & SHA-256 verification
│       ├── tasks.rs        # "Airglow Sensors" / "Airglow OpenRGB" Task Scheduler XML
│       ├── pawnio.rs       # PawnIO detection, silent install & optional removal
│       ├── config_xml.rs   # Non-destructive merge of LibreHardwareMonitor.config
│       ├── manifest.rs     # backend.json manifest shared with Airglow
│       ├── paths.rs        # %ProgramFiles%\Airglow\Backend and %LOCALAPPDATA%\Airglow paths
│       ├── result.rs       # setup-result.json and status payloads
│       ├── log.rs          # setup.log writer with rotation
│       ├── win.rs          # UAC, process control, version metadata & loopback readiness probes
│       └── zip_extract.rs  # Payload archive extraction
└── airglow-ui/     # Native Iced 0.14 GPU desktop shell & system tray
    ├── assets/             # Firefly artworks and the Geist / Geist Mono fonts (OFL, assets/fonts)
    └── src/
        ├── main.rs             # Iced daemon lifecycle, HiDPI scaling, shortcuts, DWM sync & tray bridge
        ├── brand.rs            # Procedural brand mark & dynamic live-tinted tray icon generator
        ├── theme.rs            # All 15 design token maps, Aurora glass and Nightlight flat surfaces, widget styles
        ├── motion.rs           # Motion engine: page and overlay entrances, count-ups, chart reveals, flare
        ├── aurora_sky.rs       # Aurora's living backdrop (drift, breathing, lighting-change bloom)
        ├── shell.rs            # Grouped navigation sidebar / icon rail, profile switcher & readouts
        ├── live_accent.rs      # Live LED accent for Aurora and Nightlight (legibility tuning & crossfade)
        ├── bento_grid.rs       # Custom 60 FPS 2D Bento widget with drag-and-drop & corner resize
        ├── canvas_stage.rs     # Living PC rig stage, spinning fans, airflow ribbons & X-Ray tooltips
        ├── canvas_curves.rs    # Interactive draggable fan curves & cooling graphs
        ├── canvas_widgets.rs   # Live telemetry curves, gauges, 20 effect artworks & 15 design previews
        ├── canvas_colorwheel.rs# Cached GPU HSV Color Wheel with ambient jewel halo
        ├── canvas_ambient.rs   # Firefly bokeh particles, WindowBackdropCanvas & 24-band EQ visualizer
        ├── views.rs            # Overview Bento dashboard, Tile Catalog & Workspace switcher
        ├── views_lighting.rs   # Lighting Atelier, Studio workbench, Fans Cooling Cockpit & Theater Rig
        ├── views_system.rs     # Automations, Devices, Sensor Explorer & Settings (incl. Auto-Updater)
        ├── setup_ui.rs         # In-app full install: status card, labels and one-click progress state
        ├── views_palette.rs    # Command Palette (Ctrl+K), Keyboard Shortcuts sheet & Compact Mini-Mode
        └── tray.rs             # Dynamic live-tinted Windows system tray (tray-icon + muda)
```

</details>

---

## Building from source (Windows)

You need Rust 1.90 or newer (edition 2024, through `rustup`) and the MSVC toolchain.

```powershell
# Lint, with warnings as errors
cargo clippy --workspace --all-targets -- -D warnings

# Tests
cargo test --workspace

# Release build (no console window)
cargo build --release -p airglow-ui
```

The program ends up at `target/release/airglow-ui.exe`. Rename it to `Airglow.exe` if you like. Settings live in `%APPDATA%\Airglow-rs\config.json`.

The release assets (full installer, helper pack, portable zip and `SHA256SUMS.txt`) are built by [`installer/build.ps1`](installer/build.ps1), which also builds `AirglowSetup.exe` (`cargo build --release -p airglow-setup`). It needs [Inno Setup](https://jrsoftware.org/isdl.php) 6.7+ for the installer and downloads the payloads pinned in `crates/airglow-setup/payload.lock.json` into `dist\installer\stage`.

### Localhost API

Airglow listens on `127.0.0.1:17421` so scripts on your own PC can read its status and change the preset, palette or mode: `GET /status`, `POST /preset`, `POST /palette` and `POST /mode`, all JSON.

Requests have to use a loopback `Host` header, can't include an `Origin` header (so web pages in your browser can't reach it), need `Content-Type: application/json` for POST, and must send `Authorization: Bearer <token>`. The token is in `%APPDATA%\Airglow-rs\ipc.token`. You can turn the API off under **Settings → Sensors and devices**.

### Running without hardware

Set `AIRGLOW_NO_HARDWARE=1` (any value except `0` works) to start Airglow without USB, OpenRGB or the localhost API. That's useful for tests and screenshots, and for running a second copy next to the installed one.

---

## License

MIT. See [LICENSE](LICENSE).

The bundled backends keep their own licenses: LibreHardwareMonitor 0.9.6 (MPL-2.0), PawnIO 2.2.0 (GPL-2.0-or-later with the PawnIO special exception; official signed `PawnIO_setup.exe` redistributed unmodified) and OpenRGB 1.1 (GPL-2.0-or-later; its Windows archive also bundles Qt 6.8.3 under LGPL-3.0 and other upstream components). See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and [licenses/](licenses/) for versions, upstream sources, SHA-256 hashes, license texts and our written offer for corresponding source. The installer copies both into the app folder. Install, repair and uninstall details are in the [Full install guide](docs/FULL_INSTALL.md).

<div align="center">
  <br />
  <sub>
    <a href="https://airglowrgb.com/">airglowrgb.com</a>
    &nbsp;·&nbsp;
    <a href="docs/FULL_INSTALL.md">Full Install Guide</a>
    &nbsp;·&nbsp;
    <a href="https://airglowrgb.com/supported-hardware/">Supported Hardware</a>
    &nbsp;·&nbsp;
    <a href="https://airglowrgb.com/fan-control/">Fan Control</a>
    &nbsp;·&nbsp;
    <a href="https://airglowrgb.com/download/">Download</a>
    &nbsp;·&nbsp;
    <a href="https://github.com/Heavenlystorm/airglow/releases">Releases</a>
    &nbsp;·&nbsp;
    <a href="THIRD_PARTY_NOTICES.md">Third-Party Notices</a>
    &nbsp;·&nbsp;
    <a href="LICENSE">MIT License</a>
  </sub>
</div>
