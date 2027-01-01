<p align="center">
  <a name="airglow"></a>
  <a href="https://airglowrgb.com/">
    <picture>
      <source media="(prefers-reduced-motion: no-preference)" srcset="docs/assets/airglow.svg" />
      <img src="docs/assets/airglow.webp" alt="Airglow 4" width="100%" />
    </picture>
  </a>
</p>

<p align="center">
  <strong>RGB lighting, fan curves and hardware monitoring for Windows and Linux.</strong><br />
  Free and open source. No account needed.
</p>

<p align="center">
  <a href="#install-airglow"><strong>Download</strong></a> ·
  <a href="https://airglowrgb.com/supported-hardware/">Hardware</a> ·
  <a href="https://airglowrgb.com/#light">Try the lights</a> ·
  <a href="#screenshots">App tour</a>
</p>

## Install Airglow

| System | Latest stable download |
| --- | --- |
| [Windows 10 or 11 x64](docs/FULL_INSTALL.md) | [Windows .exe](https://github.com/Heavenlystorm/airglow/releases/latest/download/Airglow-Setup-windows-x64.exe) |
| [Ubuntu, Debian or Fedora x86-64](docs/LINUX.md) | [Linux packages · .deb and .rpm](https://github.com/Heavenlystorm/airglow/releases/tag/linux-v4.0.2) |

**The packages are unsigned.** Check your download against the checksums in the [Windows](docs/RELEASE_NOTES_v4.0.2.md) or [Linux](docs/RELEASE_NOTES_linux-v4.0.2.md) release notes.

**Testing ASUS motherboard lighting?** The [4.0.3 beta 1 for Windows](docs/RELEASE_NOTES_v4.0.3-beta.1.md) adds an optional **Onboard LEDs** output alongside the three ARGB headers.

**Updating?** Open **Settings → Updates** and choose **Check for updates**. **Stable** is the default. Choose **Beta** to include prereleases, even after installing a beta manually. Windows replaces the app. Linux offers the package type you installed.

**Try it first.** Open **Airglow Preview** to arrange lights across 17 layouts without changing your hardware.

[Windows setup](docs/FULL_INSTALL.md) · [Linux setup](docs/LINUX.md) · [Portable Windows](https://airglowrgb.com/download/#portable) · [Keyboard shortcuts](#keyboard-shortcuts) · [Build from source](#building-from-source-windows)

## Screenshots

**Chapters** gives each page its own colours and artwork. Turn on **Dark mode** in **Settings → Appearance** or **Overview → Control center**. Saved Chapters looks remember the mode. These are Airglow 4.0 Preview screenshots with simulated readings and hardware output off.

### Cooling

<a href="docs/screenshots/overview.png"><img src="docs/screenshots/overview.png" alt="Cooling with CPU and GPU temperature histories, three fan speeds and an editable fan curve" width="100%" /></a>

Compare temperatures and RPM with the active curve. Select a fan speed to open its recent history. In Preview, use **Fans → Test the curve** to see how your settings respond to heat.

### Lighting

<a href="docs/screenshots/lighting.png"><img src="docs/screenshots/lighting.png" alt="Airglow Lighting with four sample zones, effect previews, profiles and a gradient colour picker" width="100%" /></a>

Pick a zone above the preview or apply an effect to the whole rig. You can mix colours, choose a profile or try one of 20 effects. Screen ambience follows your monitor, the music effects react to audio and Lighting Journeys play longer scenes.

### Fans

<a href="docs/screenshots/fans.png"><img src="docs/screenshots/fans.png" alt="Fan curve editor with simulated readings, fan and pump channels, a temperature slider and recording controls" width="100%" /></a>

Drag a point to change the curve, double-click to add a point or right-click to remove one. Choose the CPU, GPU, coolant or the hotter of CPU and GPU as the temperature source. The thermal recorder exports temperatures and fan speeds to CSV.

<details>
<summary><strong>See Studio, Devices, Automations, Appearance, Compact and Theater</strong></summary>

<table>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/screenshots/studio.png"><img src="docs/screenshots/studio.png" alt="Studio with a layer stack, lighting preview and colour controls" width="100%" /></a>
      <h3>Studio</h3>
      <p>Layer effects, adjust their colours and try different blend modes on the preview. Choose <strong>Apply Studio</strong> to send the result to connected lights. With the lights off or disconnected, choose <strong>Select Studio</strong> to keep the effect ready.</p>
    </td>
    <td width="50%" valign="top">
      <a href="docs/screenshots/devices.png"><img src="docs/screenshots/devices.png" alt="Devices with a virtual rig, lighting zones and sample sensors" width="100%" /></a>
      <h3>Devices</h3>
      <p>Check which controllers and sensors are connected. Identify a lighting zone, adjust its colour order or search for a sensor to pin to the Overview.</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/screenshots/automations.png"><img src="docs/screenshots/automations.png" alt="Automation recipes, ordered rules and a rule editor" width="100%" /></a>
      <h3>Automations</h3>
      <p>Switch profiles when a game starts, dim the lights at night or change a fan curve as temperatures rise. The highest-priority matching rule takes effect.</p>
    </td>
    <td width="50%" valign="top">
      <a href="docs/screenshots/settings.png"><img src="docs/screenshots/settings.png" alt="Appearance settings with saved looks, accent colours and rig animation controls" width="100%" /></a>
      <h3>Appearance</h3>
      <p>Choose from 16 designs. Chapters changes colour as you move between pages. Aurora follows your lights. Save looks, change the interface scale, reduce motion or cap rendering at 15, 30 or 60 FPS.</p>
    </td>
  </tr>
</table>

<table>
  <tr>
    <td width="36%" valign="top">
      <a href="docs/screenshots/compact.png"><img src="docs/screenshots/compact.png" alt="Compact window with a lighting preview, brightness slider, profiles and fan controls" width="100%" /></a>
    </td>
    <td width="64%" valign="top">
      <h3>Compact window</h3>
      <p>Press <code>Ctrl+M</code> for a 430 × 404 window with your rig, brightness, profiles, fan presets, sleep timer and power reading. Press it again to return to the full window.</p>
      <p>Closing the window leaves Airglow running in the tray by default. The tray menu also has profiles, effects, brightness and fan curves.</p>
    </td>
  </tr>
</table>

### Theater

<a href="docs/screenshots/theater.png"><img src="docs/screenshots/theater.png" alt="The sample PC in Theater with the First Light gradient, readings and brightness control" width="100%" /></a>

Press **Shift + F11** to give your lights the whole window. Temperatures, brightness and fan presets stay within reach.

### Full desk

<a href="docs/screenshots/full-rig.png"><img src="docs/screenshots/full-rig.png" alt="Theater with a sample PC, keyboard, mouse, monitor and desk lighting in a three-colour gradient" width="100%" /></a>

Use [PC layout](docs/screenshots/layout.png) to position a case, keyboard and desk lights on one canvas. This sample setup uses the **Desk · PC on left** preset.

</details>

<p><a href="https://airglowrgb.com/#wind"><img src="docs/assets/airflow.webp" alt="A fan curve over blue airflow lines. Try adjusting the curve." width="100%" /></a></p>

## What's new in 4.0.2

**Chapters now has a dark mode.** Turn it on in **Settings → Appearance** or **Overview → Control center**. Cooling uses ice blue and orange on navy, Automations uses mint on deep green, and Settings uses warm charcoal. Lighting and Studio keep their original dark colours. Saved looks remember the mode you chose.

[![Chapters in dark mode with simulated temperatures and fan speeds](docs/screenshots/chapters-dark.png)](docs/screenshots/chapters-dark.png)

### In 4.0.1

- **Cooling** now starts with two independent tiles. Choose **Customize** to move, resize or remove **Temperatures & fans** and **Fan curve**. Use **Add tile → Controls** to bring either one back or add it to another workspace.
- **Temperatures & fans** uses 15% less height at the default size. The tile below moves up to use the space. The full curve editor stays available under **Fans**, even when the curve tile is small or hidden.

### In 4.0.0

- **Chapters** is the new default design. The seven pages have distinct palettes, illustrations and transitions. Preview includes a sample PC with the First Light gradient.
- **Devices** includes the 3.6 [USB profiles](docs/USB_EXPANSION.md) for controller identification, lighting checks, RPM and battery readings. Options depend on the exact hardware. Physical verification is pending.

Upgrading from Aurora adds Cooling alongside your current layouts if a workspace slot is free. Reopen any saved layout under **Overview → Workspaces**. Other selected designs stay in place. To return to the previous look, choose **Settings → Appearance → Aurora**.

<details>
<summary><strong>Previous releases and changes</strong></summary>

### 3.5.0

**Set up the lights connected to your controller.** In **Devices → Set up LEDs**, pick one of 81 fan and strip profiles or enter a custom count. Preview series and mirrored wiring, then run a six-second light check. Use **Airglow Preview → Devices → Try LED setup** to explore on a sample PC.

Airglow can change LED counts on [five controller models](docs/LIGHTING_CHANNELS.md) when it manages the lighting service and can verify the profile. Physical checks are still pending. If an active output is missing from the layout, the whole controller can keep its last color until you restore that output.

Check Kraken X3 sensor readings in **Devices**. To share a result or request a device, choose **Hardware report** and review the exact text before copying it.

### 3.4.1

**Quieter app startup on the five-port NZXT Control Hub** (`1e71:2022`). Airglow checks the hub’s live reports and skips fan detection when the fans are already configured. If the reports are missing or unclear, Airglow runs detection once.

A timely first temperature reading lets Airglow start directly on your saved fan curve. Heat or missing readings can still raise fan speeds for safety. Fans may also spin up on a cold start, USB reconnect or wake from sleep.

### 3.4.0

- Install the native Linux app on Ubuntu, Debian or Fedora. Linux reads motherboard fan speeds and controls supported USB hubs.
- Windows accepts padded USB reports from NZXT hubs, preventing the repeated fan detection that caused speed surges in beta 1.
- A live temperature can still raise fan speeds when another sensor disappears. Airglow waits for missing readings before it lets the affected curve slow down.
- USB fan tests stop if a hub or monitored port changes. A lighting error on a shared controller no longer blocks cooling commands.
- Auto-Tune stops if a header refuses a speed change. Fan assignments stay with the sensor server they came from.
- Airglow keeps device assignments across reordering and respects dismissed OpenRGB zones.

### 3.3.0

**Start with lighting, fans or sensors.** The new setup guide checks which controllers and services are available and suggests what to do next. The 3.3.0 installer adds **Airglow Preview** to the Start menu. After an in-app update, run `.\Airglow.exe --preview` in the app folder to explore with hardware output off.

- Search all sensor readings and see which ones are pinned to your dashboard. Airglow labels simulated and cached data and distinguishes missing readings from zero.
- Apply an effect to one zone or the whole rig, edit profiles and review changes before replacing a saved Studio effect or tuned fan curve.
- Restore a rig with a recovery copy of your previous setup. Server addresses and the OpenRGB connection preference stay local.
- Choose optional hardware setup, startup and desktop shortcuts during installation. Upgrades keep your sign-in preference.

[Release notes for 3.3.0](docs/RELEASE_NOTES_v3.3.0.md) · [Full install guide](docs/FULL_INSTALL.md) · [Download](https://github.com/Heavenlystorm/airglow/releases/latest)

### 3.2.1

**Maximized windows now fit the Overview on startup.** With Auto scaling, repeated Windows resize events could make the bottom row scroll out of view on 1440p displays. Airglow now measures the usable window area as it opens.

[Release notes for 3.2.1](docs/RELEASE_NOTES_v3.2.1.md) · [Full install guide](docs/FULL_INSTALL.md) · [Download](https://github.com/Heavenlystorm/airglow/releases/latest)

### 3.2.0

**Aurora has a new Overview.** A ribbon above your workspace follows the colours of your lights. The rig preview has continuous LED rings, and you can see each profile’s effect before switching. Choose **Aurora** in **Settings → Appearance** and set **Rig style** to **Living**.

- Compare CPU and GPU readings in mint and lilac. Choose **1 min**, **5 min** or **10 min** on the power tile to change the charts and their displayed ranges together.
- The default layout fits at 1280 × 720. Your active profile stays in the quick picks even with a long list of profiles.
- The case-fan reading excludes identified pumps. Missing readings are easier to distinguish from zero, and pausing the lighting preview saves work.

[Release notes for 3.2.0](docs/RELEASE_NOTES_v3.2.0.md)

#### 3.1 and earlier

| Version | Main change |
| --- | --- |
| [3.1.2](docs/RELEASE_NOTES_v3.1.2.md) | Configurable minimum fan speed and zero-RPM support on compatible controllers |
| [3.1.1](docs/RELEASE_NOTES_v3.1.1.md) | Fan handover, thermal sensor selection, sleep and resume, accessibility and installer fixes |
| [3.1.0](docs/RELEASE_NOTES_v3.1.0.md) | 3.4x core / 321x tab-switch perf overhaul, auto software rendering fallback, and setup/UI hardening |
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

<details>
<summary><strong>Performance and release files</strong></summary>

The original Windows measurements below are estimates for one setup. Hardware, effects and the number of connected LEDs affect the results.

| Measurement | Estimate |
| --- | --- |
| Cold start | 600–700 ms |
| Lighting with 236 LEDs at 30 FPS | 1% CPU |
| Idle in the tray | 0.23% CPU |
| Windows installer | 59 MB |
| Standalone executable | 24 MB |

[Latest Windows installer](https://github.com/Heavenlystorm/airglow/releases/latest/download/Airglow-Setup-windows-x64.exe) · [Linux packages](https://airglowrgb.com/#linux-build) · [Release history](https://github.com/Heavenlystorm/airglow/releases)

</details>

## Features

Airglow controls supported NZXT and ASUS Aura devices over USB. The included OpenRGB service connects other compatible lights. Windows uses LibreHardwareMonitor for sensors and fan headers. Linux reads kernel sensors and controls supported USB hubs. Motherboard fan speeds are read-only on Linux. [Check your model](https://airglowrgb.com/supported-hardware/) or read the [Linux guide](docs/LINUX.md).

<details>
<summary><strong>Lighting effects, fan controls and supported devices</strong></summary>

### Lighting

- 20 effects: Solid, Breathing, Colour cycle, Rainbow wave, Gradient, Comet, Aurora, Firefly swarm, Meteor shower, Heat map, Temperature, Screen ambience, Music spectrum, Music pulse, Studio layers, Off, and the four Lighting Journeys (Celestial odyssey, Abyssal reef, Tempest nocturne, Solar genesis).
- Screen ambience captures the desktop with Win32 GDI. The music effects use WASAPI loopback and an FFT, so they work with any audio.
- Studio layers blend with Normal, Add, Screen or Multiply, with 30 steps of undo and a 24-band EQ view.
- Colour wheel, swatches, colour harmonies and saved profiles.

### Fans and sensors

- Fan control per channel through LibreHardwareMonitor, set to Curve, Steady or Auto. The full installer (or **Install everything**) sets up LibreHardwareMonitor and PawnIO for you.
- Curves can follow the CPU, the GPU, the coolant or the hotter of CPU and GPU, with 0 to 8 °C of hysteresis.
- Auto-tune checks live readings, excludes pumps from the sweep and stops on sensor loss or a thermal limit. Review the proposed curve before applying it.
- A 20 % anti-stall minimum by default (configurable down to 0 % for Zero-RPM fan stop), full speed above 95 °C, fans that hold their speed if sensors disappear, and hub fans set to a safe speed when Airglow exits.
- Search the readings exposed by your hardware and pin them to Overview. The list is paginated so every result is reachable.
- A thermal recorder with CSV export.

### Hardware

- NZXT HUE 2 and Control Hub, and ASUS Aura, over USB HID without extra drivers. *(Note: NZXT RGB & Fan Controller revisions `0x2011`, `0x2019`, and `0x201F` support USB fan control only — their lighting uses a newer protocol outside HUE 2.)*
- Compatible devices exposed by an OpenRGB SDK server. Both desktop installers include one. An existing local server can stay in use.
- A check for other RGB software that would conflict.

### Lighting channels and device testing

Look up your model or USB ID in the [hardware finder](https://airglowrgb.com/supported-hardware/#finder). Check lighting, fan control and speed readings separately.

- [Set up LEDs](docs/LIGHTING_CHANNELS.md) walks through a detected but empty output, series and mirrored wiring, checking the light order, undoing a change and preserving the layout after a restart.
- [Kraken X3 readings](docs/KRAKEN_TELEMETRY.md) come from the existing sensor provider. [Govee and DDP](docs/OPENRGB_NETWORK_LIGHTING.md) use the configured lighting server.
- [Report a device](docs/HARDWARE_TESTS.md) from **Devices → Hardware report**. Choose what to share and inspect the exact text before copying. The report stays on your computer unless you share it.
- [Contribute hardware data](docs/HARDWARE_CATALOG.md) for a component, alias, hardware revision or test. See the [OpenRGB trial](docs/OPENRGB_TRIAL.md), [profile ownership](docs/BRIDGE_OWNERSHIP.md) and [protocol tests](docs/OPENRGB_ZONE_PROTOCOL.md) for the controls that protect existing setups.

<a name="everything-else"></a>

### Workspace and controls

- Overview tiles you can drag, resize from 1×1 to 4×3 and spread over several workspaces. View the last 1, 5 or 10 minutes of sensor history.
- Tray menu, global hotkeys (`Ctrl+Alt+Shift+L / P / A`), Theater mode (`Shift+F11`) and a command palette (`Ctrl+K`).
- Windows checks the downloaded app against `SHA256SUMS.txt` before installation. On Linux, compare your downloaded package with `SHA256SUMS` from the same release, then open it in your software installer.
- Rig backups as JSON, automatic import from Airglow 1.x, and a config file that gets repaired instead of reset when one setting can't be read.
- A localhost API for your own scripts (see [below](#localhost-api)).

</details>

<details>
<summary><strong>All 16 designs</strong></summary>

<br />

| Design | Look |
| --- | --- |
| **Chapters** (default) | A different palette for each page, with a Cooling workspace, animated transitions and illustrated navigation |
| **Aurora** | Smoked panels, a ribbon in the colours of your lights and mint and lilac charts |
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

## Getting started on Windows

Choose a [Windows download](https://airglowrgb.com/download/) and verify its SHA-256 against `SHA256SUMS.txt` from the same [GitHub release](https://github.com/Heavenlystorm/airglow/releases/latest). Published builds also have GitHub Actions provenance. Airglow is unsigned. If the hash differs or you cannot verify the source, stop before running it.

| What you want | Where to start |
| --- | --- |
| Lighting, sensors and fan control | Run `Airglow-Setup-windows-x64.exe`. Full hardware setup needs an administrator account. It installs PawnIO, LibreHardwareMonitor, OpenRGB and any required Visual C++ runtime. |
| Direct USB lighting or your own sensor and RGB services | Use the same installer. Clear hardware setup if you want to keep all services under your own management. |

### Your first session

<img src="docs/screenshots/setup-guide.png" alt="Airglow Preview guide with a sample PC and a choice of lighting, fans or sensors" width="100%" />

<sub>Airglow 4.0 Preview. Choose Guide from Cooling or use Ctrl + K to open the setup guide.</sub>

- **Try it alongside your installed app.** Choose **Airglow Preview** in the Start menu, open `Preview.cmd` from the extracted portable ZIP or run `.\Airglow.exe --preview`. Changes stay in `%APPDATA%\Airglow-rs\Preview`. The preview starts with simulated temperatures and power. It disables hardware output, the local API, setup, updates and global hotkeys. Close the window to quit.
- **Install only what you need.** On **Ready to Install**, keep hardware setup selected for the managed services. Clear it to keep using your existing tools. On a fresh install you can also choose whether to start Airglow in the tray at sign-in and create a desktop shortcut. Upgrades keep your sign-in preference.
- **Choose a goal.** On a new profile, pick **Lighting**, **Fans** or **Sensors**. The guide checks your connections and suggests a next step. **Go to Overview** skips it. Reopen it with **Ctrl + K → Setup guide**. If Airglow is closed, you can start it with `.\Airglow.exe --setup-guide`.
- **Quit before upgrading.** Right-click the tray icon and choose **Quit Airglow**. From 3.3.0 you can also press **Ctrl + K**, search for **Quit Airglow** and confirm. Closing the window normally leaves Airglow in the tray.
- **Check the data.** **Devices** lists controllers, zones and sensor readings. Search by device, sensor or unit, then choose **Pin**. New regular profiles use Windows readings until hardware sensors connect. To opt in to simulated readings, use **Settings → General**.
- **Recover an import.** In **Settings → Backup and diagnostics**, review the selected file before restoring. Airglow saves your current rig locally first. Choose **Restore previous setup…** to bring it back. Each import replaces the previous recovery copy. Export a separate backup for longer-term storage.

The installer puts the app in `%LOCALAPPDATA%\Programs\Airglow`. Your normal profile is `%APPDATA%\Airglow-rs\config.json`. Airglow imports supported 1.x settings on first launch. See the [full install guide](docs/FULL_INSTALL.md) for administrator permissions, server addresses, recovery, upgrades and removal. In an installed or extracted copy, open `FULL_INSTALL.md` beside `Airglow.exe`.

---

## Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| `Esc` / `Ctrl+Enter` | Cancel / confirm the dialog for a saved change or import |
| `1` – `7` / `Ctrl+1` – `Ctrl+7` | Switch pages |
| `Ctrl +` / `Ctrl -` | Make the interface bigger / smaller |
| `Ctrl + 0` | Reset the interface scale to Auto |
| `F11` | Fullscreen |
| `Shift + F11` | Theater mode |
| `Ctrl + M` | Compact window |
| `Ctrl + K` | Command palette |
| `←` / `→` / `Enter` | Choose a goal and follow the suggested action in the setup guide |
| `Ctrl + B` | Show the full sidebar in narrow windows, or fold it to icons |
| `?` / `Ctrl + /` | List of shortcuts |
| `↑` / `↓` / `Enter` | Move through and run command palette items |
| `Ctrl + Z` / `Ctrl + Y` | Undo / redo in Studio |
| `Esc` | Cancel a confirmation, close an overlay or leave the setup guide |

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
│       ├── config.rs       # 16 design palettes, AppearanceConfig, Saved Looks, atomic JSON storage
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
    ├── assets/             # Chapters and Firefly artwork, Geist / Geist Mono fonts (OFL, assets/fonts)
    └── src/
        ├── main.rs             # Iced daemon lifecycle, HiDPI scaling, shortcuts, DWM sync & tray bridge
        ├── brand.rs            # Procedural brand mark & dynamic live-tinted tray icon generator
        ├── chapters/           # Cooling dashboard, fan history, device diagram and page transitions
        ├── theme.rs            # All 16 design token maps, Aurora glass and Nightlight flat surfaces, widget styles
        ├── motion.rs           # Motion engine: page and overlay entrances, count-ups, chart reveals, flare
        ├── aurora_sky.rs       # Aurora's living backdrop (drift, breathing, lighting-change bloom)
        ├── shell.rs            # Grouped navigation sidebar / icon rail, profile switcher & readouts
        ├── live_accent.rs      # Live LED accent for Aurora and Nightlight (legibility tuning & crossfade)
        ├── bento_grid.rs       # Custom 60 FPS 2D Bento widget with drag-and-drop & corner resize
        ├── canvas_stage.rs     # Living PC rig stage, spinning fans, airflow ribbons & X-Ray tooltips
        ├── canvas_curves.rs    # Interactive draggable fan curves & cooling graphs
        ├── canvas_widgets.rs   # Live telemetry curves, gauges, 20 effect artworks & 16 design previews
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

## USB controller work in this source tree

[USB controls and readings](docs/USB_EXPANSION.md) lists the experimental lighting, monitoring and identification profiles in Devices. It also explains the optional Linux access rules for Keychron and Logitech. Hardware checks are still pending. Review the limits for your exact device before trying any changes.

## Building from source (Windows)

[Windows CI](https://github.com/Heavenlystorm/airglow/actions/workflows/ci.yml) · [Linux CI](https://github.com/Heavenlystorm/airglow/actions/workflows/linux.yml) · [Linux build instructions](docs/LINUX.md)

You need Rust 1.90 or newer (edition 2024, through `rustup`) and the MSVC toolchain.

```powershell
# Lint, with warnings as errors
cargo clippy --locked --workspace --all-targets -- -D warnings

# Tests
cargo test --locked --workspace

# Check installer choices on a simulated Inno Setup form
pwsh -NoProfile -File installer/test-ready.ps1

# Release build (no console window)
cargo build --locked --release -p airglow-ui -p airglow-setup

# Package the release binaries and verify versions, checksums and archive contents
pwsh -NoProfile -File installer/build.ps1 -NoBuild
pwsh -NoProfile -File installer/test-packages.ps1
```

The program ends up at `target/release/airglow-ui.exe`. Rename it to `Airglow.exe` if you like. Settings live in `%APPDATA%\Airglow-rs\config.json`.

The release assets (full installer, helper pack, portable zip and `SHA256SUMS.txt`) are built by [`installer/build.ps1`](installer/build.ps1), which also builds `AirglowSetup.exe` (`cargo build --release -p airglow-setup`). It needs [Inno Setup](https://jrsoftware.org/isdl.php) 6.7+ for the installer and downloads the payloads pinned in `crates/airglow-setup/payload.lock.json` into `dist\installer\stage`.

Windows packaging and verification read the workspace version from `Cargo.toml`. An explicit `-Version` must match, including any beta suffix. The [Ready page checks](installer/test-ready.ps1) use the same Inno compiler and run without installing Airglow. Use `-IsccPath` if the compiler is outside its usual location. Reserve `installer/smoke-test.ps1` for a disposable Windows runner because it performs a real install and uninstall.

### Localhost API

Airglow listens on `127.0.0.1:17421` so scripts on your own PC can read its status and change the preset, palette or mode: `GET /status`, `POST /preset`, `POST /palette` and `POST /mode`, all JSON.

Requests have to use a loopback `Host` header, can't include an `Origin` header (so web pages in your browser can't reach it), need `Content-Type: application/json` for POST, and must send `Authorization: Bearer <token>`. The token is in `%APPDATA%\Airglow-rs\ipc.token`. You can turn the API off under **Settings → Sensors and devices**.

### Running without hardware

Use `.\target\release\airglow-ui.exe --preview` for an isolated interactive session. For screenshot automation, `AIRGLOW_NO_HARDWARE=1` disables hardware writes and the localhost API while retaining read-only sensor polling. Set a distinct `AIRGLOW_INSTANCE_TAG` and point `APPDATA` and `LOCALAPPDATA` at temporary folders before running a second copy with that flag.

---

<p><a href="https://airglowrgb.com/supported-hardware/"><img src="docs/assets/connect.webp" width="100%" alt="Two four-pin leads and a row of LEDs. Look up your hardware." /></a></p>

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
    &nbsp;·&nbsp;
    <a href="https://www.reddit.com/r/AirglowRGB/">r/AirglowRGB</a>
  </sub>
</div>
