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
  <a href="https://github.com/Heavenlystorm/airglow/releases/latest"><strong>Download v2.8.0</strong></a>
  &nbsp;·&nbsp;
  <a href="https://airglowrgb.com/">Website</a>
  &nbsp;·&nbsp;
  <a href="docs/RELEASE_NOTES_v2.8.0.md">v2.8.0 Release Notes</a>
  &nbsp;·&nbsp;
  <a href="#keyboard-shortcuts">Shortcuts</a>
  &nbsp;·&nbsp;
  <a href="#building-from-source-windows">Build from Source</a>
</p>

<br />

<img src="docs/screenshots/overview-aurora.png" alt="Airglow 2.7.0 Overview in the Aurora design: frosted glass over a glow tinted by the rig lighting, with the diffused-light rig canvas running Rainbow wave, gauges, and telemetry sparklines" width="100%" />

<em>Airglow 2.7.0 Overview in the default <strong>Aurora</strong> design: frosted glass over a glow that takes the colour of your lights, Geist type, a lighting canvas where fan rings and strips glow like real diffused LEDs, live telemetry sparklines, gauges and charts.</em>

</div>

<br />

<div align="center">

| Cold Startup | Active Lighting | System Tray Idle | Portable Binary |
| :---: | :---: | :---: | :---: |
| **`~600–700 ms`** | **`~1% CPU`** *(236 LEDs @ 30 FPS)* | **`~0.23% CPU`** | **`~24 MB .exe`** *(zero WebView2)* |

</div>

---

## What's New in 2.8.0

> [!TIP]
> **Airglow 2.8.0 tunes your fans for you.** Read the [v2.8.0 Release Notes](docs/RELEASE_NOTES_v2.8.0.md), or grab `Airglow.exe` from [Latest Releases](https://github.com/Heavenlystorm/airglow/releases/latest).

- **Fan auto-tune.** Start it on the Fans page, then play a game or run a benchmark. Airglow finds where each fan with a speed reading stops and restarts, and the speed above which more airflow stops paying off.
- **A Tuned curve you apply yourself.** The proposal shows dashed on the chart and is saved as **Tuned** next to Silent, Balanced and Performance, including in the tray.
- **Safe by design.** The run stops at 85 °C or on sensor loss, pauses if your game closes, and always hands the fans back to your own curve.

## Previously in 2.7.1

> [!TIP]
> **Airglow 2.7.1 makes Screen ambience lag-free and repairs configs instead of resetting them.** Read the [v2.7.1 Release Notes](docs/RELEASE_NOTES_v2.7.1.md).

- **Screen ambience without lag.** The desktop capture moved to its own thread, so it no longer delays LED frames and fan control.
- **Config repair instead of reset.** One setting Airglow can't read (for example an effect from a newer version) is reset or removed on its own; the rest of your config stays, and the original is kept as `config.json.pre-repair-*`.
- **No more recording stutters.** Cooling-recorder checkpoints are written on a background thread, so long recordings no longer interrupt the lighting and fan loop.

## Previously in 2.7.0

> [!TIP]
> **Airglow 2.7.0 makes the lighting canvas glow.** Read the [v2.7.0 Release Notes](docs/RELEASE_NOTES_v2.7.0.md).

- **Diffused light** — fan rings light up as continuous rings and strips as soft light tubes, with smooth glow and no more stepped halos.
- **60 FPS colour glide** — the canvas flows between engine frames on the Overview, Lighting page, Theater and mini window.
- **Clearer sidebar type** and narrow-window fixes for the effect switch and Devices rows.
- **More fan and config safety** — hub fans are parked at a safe speed when Airglow stops, stalled sensors are detected, broken fan curves are repaired, and a locked `config.json` is never overwritten with defaults.

## Previously in 2.6.2

> [!TIP]
> **Airglow 2.6.2 is a fan-safety and reliability release.** Read the [v2.6.2 Release Notes](docs/RELEASE_NOTES_v2.6.2.md).

- **Fans hold their speed when sensors drop out** — no more ramping down to the failsafe duty when LibreHardwareMonitor disappears.
- **90 °C override covers the hub fans** and demo temperatures can no longer drive real fans; the bulk curve switch skips pumps.
- **Safer imports and updates** — rig backups keep your LHM/OpenRGB/IPC settings, non-ASCII install paths update correctly, and a non-ASCII hex colour no longer crashes the app.

## Previously in 2.6.1

> [!TIP]
> **Airglow 2.6.1 makes Lighting colours accurate on real hardware.** Read the [v2.6.1 Release Notes](docs/RELEASE_NOTES_v2.6.1.md), or grab `Airglow.exe` from [Latest Releases](https://github.com/Heavenlystorm/airglow/releases/latest).

- **NZXT colour order fixed** — green no longer lights pink (and pink no longer lights green); the hub's GRB wire order is handled internally.
- **Zones matched by id** — NZXT channels and ASUS ARGB headers follow `nzxt-hub/chN` / `asus-aura/argbN`, and OpenRGB controllers receive only their own zones' LEDs.
- **Identify cycles R / G / B / white** — a quick colour-order test for any zone.

## Previously in 2.6.0

> [!TIP]
> **Airglow 2.6.0 adds multi-minute Lighting Journeys, a hardened localhost IPC API, a lower-allocation engine/sensor pipeline, and a sweeping reliability &amp; safety pass.** Read the [v2.6.0 Release Notes](docs/RELEASE_NOTES_v2.6.0.md), or grab `Airglow.exe` from [Latest Releases](https://github.com/Heavenlystorm/airglow/releases/latest).

- **4 Multi-Minute Lighting Journeys** — *Celestial Odyssey*, *Abyssal Reef*, *Tempest Nocturne*, and *Solar Genesis*: seamless 5-act visual symphonies (`3m20s–3m40s`) with live act pills, progress scrubbing, speed scaling, and per-zone journey timing.
- **Authenticated Localhost IPC (`127.0.0.1:17421`)** — Loopback-only HTTP/1.1 JSON API (`GET /status`, `POST /preset`, `POST /palette`, `POST /mode`) protected by loopback `Host` validation, `Origin` rejection, strict JSON content-type checks, per-install bearer token (`ipc.token`), and a toggle in **Settings → Sensors and devices**.
- **Lower-Allocation Engine, Sensors &amp; True Focus Pausing** — Persistent HTTP/1.1 keep-alive + zero-DOM LHM parsing, stack-streamed USB HID packets, pooled engine frames, event-driven tray/hotkey wakeups (zero idle timer), and real unfocused/minimized UI pausing behind games.
- **Safety &amp; Reliability Hardening** — Corrupt `config.json` backup + autosave guard, `sync_all()` crash-durable writes, `airglow-crash.log` panic trace in release builds, end-to-end 20% fan/pump anti-stall enforcement, mandatory `SHA256SUMS.txt` update verification, and coalesced Studio undo.

## Previously in 2.5.0

> Read the [v2.5.1 Release Notes](docs/RELEASE_NOTES_v2.5.1.md) &amp; [v2.5.0 Release Notes](docs/RELEASE_NOTES_v2.5.0.md).

- **Aurora, the new default design** — Frosted glass panels float over soft colour fields that take the colour your rig is showing. Calmer screens: fewer badges, open lists, one accent per card. Existing installs keep their design; switch in **Settings → Appearance**.
- **Geist everywhere** — Geist and Geist Mono replace the system fonts on every design except the retro ones; big readings use Geist Light.
- **2.5.1** — Load and hotspot tiles show each reading once, with a live graph of their own history.
- **Motion** — Pages glide in, Overview tiles rise in sequence, numbers count up, gauges sweep, charts draw themselves and live graphs glide between samples. Lighting changes make the rig board bloom, and Aurora's sky slowly breathes. Choose *Match Windows*, *Full*, *Reduced* or *Off* in **Settings → Appearance → Motion**; nothing animates while the window is unfocused or in the tray.

## Previously in 2.4.0

> Read the [v2.4.0 Release Notes](docs/RELEASE_NOTES_v2.4.0.md).

- **Nightlight, the new default design** — The interface takes its accent from the colour your rig is showing, tuned for contrast and crossfaded over about 400 ms. Cards separate by tone instead of outlines, and every control has distinct hover, press and selected states. Existing installs keep their design; switch in **Settings → Appearance**.
- **Grouped sidebar on every design** — **Light** (Overview, Lighting, Studio), **Air** (Fans, Automations) and **Rig** (Devices, Settings), with a profile switcher, search (`Ctrl+K`), live temperatures and the lights switch always in the same place. Narrow windows get an icon rail with tooltips; `Ctrl+B` shows the full sidebar or pins the rail.
- **Calmer pages** — Sentence-case section titles instead of all-caps labels, page names that match the sidebar (Fans, Automations, Stage), Settings sections in the sidebar instead of a second sidebar, and swatches that wrap in narrow windows.

## Previously in 2.2.1

> Read the [v2.2.1 Hotfix Notes](docs/RELEASE_NOTES_v2.2.1.md) & [v2.2.0 Release Notes](docs/RELEASE_NOTES_v2.2.0.md).

- **In-App Updater & Restart Fix (`v2.2.1`)** — Fixed Windows `CreateProcessW` creation flags (`CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP`) so **Update & Restart** reliably launches the swap script, replaces `Airglow.exe`, and restarts automatically.

### Highlights from 2.2.0

- **Low-GPU Overview Mode & Widget Geometry Caching** — Toggle the Overview **Lighting canvas** between **Live** and **Static (low GPU)** right from the tile header (or Control Center / Settings / `Ctrl+K`), plus `canvas::Cache` on `UiIconCanvas` & Overview instruments and tab/focus-aware frame throttling (4 Hz when unfocused or on static tabs).
- **Halo-Free Overview Telemetry Tiles** — Cleaner, crisper Overview cards and instrument charts without radial washes or neon glow halos.
- **Hardened Tray Lifecycle & Single-Instance Focus** — Persists minimize-to-tray on close, supports `--background` silent autostart, and wakes/focuses the existing tray instance when re-launched instead of starting a duplicate process.
- **Richer Tray Menu, Window Persistence, Global Hotkeys & Native File Picker** — Live checkmarks + Brightness presets in the system tray menu, persisted window size/position/last tab across restarts, toggleable global hotkeys (`Ctrl+Alt+Shift+L / P / A`), and a native Windows **Browse…** picker for `.json` rig backups.

---

## Previously in 2.1.0

> Read the [v2.1.0 Release Notes](docs/RELEASE_NOTES_v2.1.0.md).

- **Auto-HiDPI Scaling & Crisp Zoom** — Automatically scales crisp vector UI at `1.25×` on 1440p/ultrawide displays, `1.50×` on 4K displays, and `1.0×` at 1440×900 — plus manual `Auto / 100% / 115% / 125% / 140%` presets and `Ctrl +` / `Ctrl -` / `Ctrl 0` zoom shortcuts.
- **Live 60 FPS 2D Bento Overview & Tile Workshop** — Grab any tile header (or anywhere in **`Customize`** mode) to drag-and-drop with snap-slot guides and automatic 2D reflow, resize corners smoothly (`1×1` up to `4×3`), manage multiple workspaces, and add Controls (*Desk Display*, *Lighting Lookbook*), built-in Sensors, or any of 222+ live LibreHardwareMonitor sensors.
- **Tactile Chrome, Frosted Dock & Full-Viewport Modes** — Centered frosted navigation dock with vector icons across all 7 tabs, milled-hardware controls, cached atmospheric `WindowBackdropCanvas`, Fullscreen (`F11`), and Theater Rig mode (`Shift+F11`) with floating HUD pills.
- **SHA-256 Verified GitHub Auto-Updater & Rig Backups** — Built-in **`Stable` | `Beta`** release checks against `Heavenlystorm/airglow` with `SHA256SUMS.txt` verification, 1-click download & restart-to-update, plus JSON Rig Backup Export/Import.

---

## Visual Tour

<table>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/screenshots/lighting-aurora.png">
        <img src="docs/screenshots/lighting-aurora.png" alt="Airglow 2.7.0 Lighting page in Aurora running the Aurora effect on the diffused-light 12-zone rig stage, with 20 effects, colour wheel, and speed and brightness controls" width="100%" />
      </a>
      <p><strong>Lighting &amp; 4 Multi-Minute Journeys</strong> — 5-act journey timeline with live act pills and scrubbing, 20 live-animated effects, 10 Colour Harmonies, clickable Zone Filter bar, Quick Profiles &amp; 164px jewel-halo HSV Color Wheel.</p>
    </td>
    <td width="50%" valign="top">
      <a href="docs/screenshots/studio-aurora.png">
        <img src="docs/screenshots/studio-aurora.png" alt="Airglow 2.6.0 Studio Multi-Layer Composer in Aurora with stacked visual layers and live rig preview" width="100%" />
      </a>
      <p><strong>Studio Multi-Layer Composer</strong> — Stack visual &amp; audio-reactive layers with <code>Normal</code>, <code>Add</code>, <code>Screen</code>, and <code>Multiply</code> blend modes, curated palettes, coalesced 30-step Undo/Redo &amp; live 30&nbsp;FPS real-rig preview.</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/screenshots/fans-aurora.png">
        <img src="docs/screenshots/fans-aurora.png" alt="Airglow 2.6.0 Fans page in Aurora tinted blue with draggable curve editor and seven live fan channels" width="100%" />
      </a>
      <p><strong>Fans &amp; Thermal Curves</strong> (tinted blue by the rig lights) — Draggable curve editor with thermal regime bands, end-to-end 20% hardware anti-stall floor, <code>0–8 °C</code> acoustic hysteresis, 7 live LHM fan bars &amp; crash-safe CSV thermal session recorder.</p>
    </td>
    <td width="50%" valign="top">
      <a href="docs/screenshots/settings-ipc-aurora.png">
        <img src="docs/screenshots/settings-ipc-aurora.png" alt="Airglow 2.6.0 Settings page in Aurora showing the authenticated localhost IPC toggle on 127.0.0.1:17421" width="100%" />
      </a>
      <p><strong>Authenticated Localhost IPC &amp; Settings</strong> — Loopback-only <code>127.0.0.1:17421</code> HTTP JSON API guarded by per-install <code>ipc.token</code> bearer auth and toggleable in Settings, alongside the <code>SHA256SUMS.txt</code>-verified updater.</p>
    </td>
  </tr>
</table>

<table>
  <tr>
    <td width="36%" valign="top">
      <a href="docs/screenshots/compact-mini.png">
        <img src="docs/screenshots/compact-mini.png" alt="Airglow 2.6.0 Compact Companion Mini-Mode widget in Aurora" width="100%" />
      </a>
      <p><strong>Compact Companion (<code>Ctrl+M</code>)</strong> — Sleek <code>430×404</code> widget with live rig preview, brightness slider, profile pills, fan presets, Sleep timer &amp; live wattage.</p>
    </td>
    <td width="64%" valign="top">
      <a href="docs/screenshots/paper-light.png">
        <img src="docs/screenshots/paper-light.png" alt="Airglow 2.6.0 Overview in the Daylight Paper light design" width="100%" />
      </a>
      <p><strong>15 Designs incl. Daylight Paper</strong> — Crisp borderless Overview in light mode with seamless Windows 11 DWM native titlebar tinting across dark, light, retro CRT, and high-contrast themes.</p>
    </td>
  </tr>
</table>

---

## Core Capabilities

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>Lighting &amp; Studio Composer</h3>
      <ul>
        <li><strong>20 Live-Animated Effects</strong> — <em>Solid</em>, <em>Breathing</em>, <em>Colour cycle</em>, <em>Rainbow wave</em>, <em>Gradient</em>, <em>Comet</em>, <em>Aurora</em>, <em>Firefly swarm</em>, 4 multi-minute <em>Lighting Journeys</em> (<em>Celestial odyssey</em>, <em>Abyssal reef</em>, <em>Tempest nocturne</em>, <em>Solar genesis</em>), <em>Meteor shower</em>, <em>Heat map</em>, <em>Temperature</em>, <em>Screen ambience</em> (native Win32 GDI), <em>Music spectrum</em> &amp; <em>Music pulse</em> (native WASAPI loopback FFT), <em>Studio layers</em>, and <em>Off</em>.</li>
        <li><strong>10 Colour Harmonies &amp; 350 ms Crossfade</strong> — Smooth hardware crossfading paired with a cached GPU jewel-halo HSV Color Wheel, Secondary colour &amp; Swap.</li>
        <li><strong>Studio Multi-Layer Workbench</strong> — Stack visual &amp; audio-reactive layers with <code>Normal</code>, <code>Add</code>, <code>Screen</code>, and <code>Multiply</code> blend modes, coalesced 30-step Undo/Redo, live 24-band EQ, and <strong>30 FPS real-rig previewing</strong> on a dedicated non-blocking hardware thread.</li>
      </ul>
    </td>
    <td width="50%" valign="top">
      <h3>Cooling, Curves &amp; Telemetry</h3>
      <ul>
        <li><strong>Draggable Fan Curves</strong> — Piecewise curves with thermal regime bands, live hover crosshair probes, and configurable <strong>acoustic hysteresis (<code>0–8 °C</code>)</strong>.</li>
        <li><strong>Fan Auto-tune</strong> — Measures stall and restart speeds, then finds the quiet knee under your own game load and proposes a <em>Tuned</em> curve; stops at 85 °C and always restores your fans.</li>
        <li><strong>Hardware Safety Guardrails</strong> — 20% anti-stall safety floor and automatic 90 °C emergency 100% override.</li>
        <li><strong>LibreHardwareMonitor Telemetry</strong> — Live motherboard/AIO fan channel control (<em>Curve / Steady / Auto</em>), 222+ searchable sensors, CPU/RAM/power graphs, and CSV thermal session recording.</li>
      </ul>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>Appearance Studio &amp; Living Rig Stage</h3>
      <ul>
        <li><strong>15 Interface Designs</strong> — Default <em>Aurora</em> (frosted glass lit by your rig), <em>Nightlight</em>, <em>Firefly</em>, plus dark, daylight, phosphor CRT, and high-contrast themes.</li>
        <li><strong>Deep Personalisation</strong> — Live <code>#HEX</code> Accent Overrides + curated swatches, Saved Looks, Rig Stage Styles (<em>Living / Architectural / Minimal</em>), GPU Power Mode (<code>15 / 30 / 60 FPS</code>), and automatic <strong>Windows 11 DWM native titlebar tinting</strong>.</li>
        <li><strong>Living PC Case Stage</strong> — Spinning 7-blade fans scaled to live RPM, toggleable thermal airflow ribbons, AIO OLED CPU readout, matrix keyboard lighting, hover X-Ray tooltips, and snap-to-grid <strong>Arrange</strong> mode.</li>
      </ul>
    </td>
    <td width="50%" valign="top">
      <h3>Direct Hardware &amp; Smart Automations</h3>
      <ul>
        <li><strong>Native USB HID</strong> — Direct driverless support for <strong>NZXT HUE 2 / Control Hub</strong> and <strong>ASUS Aura</strong> USB controllers.</li>
        <li><strong>OpenRGB SDK &amp; Conflict Guard</strong> — Built-in OpenRGB TCP client, RGB software conflict detection, and dynamic live-tinted Windows system tray.</li>
        <li><strong>Smart Rules Engine &amp; Migration</strong> — Time, active app, temperature, and idle triggers with a Live Engine Evaluator, plus 1-click migration from Airglow 1.x configs.</li>
      </ul>
    </td>
  </tr>
</table>

<details>
<summary><strong>Browse all 15 built-in Interface Designs</strong></summary>

<br />

| Design | Aesthetic |
| --- | --- |
| **Aurora** *(default)* | Frosted glass over the glow of your rig |
| **Nightlight** | Ink-violet calm, lit by the colour of your rig |
| **Firefly** | Dusk plum, glowing lantern moth, apricot and mint |
| **Graphite** | Charcoal workshop, warm ivory and brass |
| **Paper** | Daylight paper and dark ink |
| **Midnight** | Deep navy and azure signal |
| **Kiln** | Near-black studio and ember orange |
| **Lumen** | Violet-black and blueprint brass |
| **Neon** | Deep indigo and magenta signal |
| **Spore** | Warm espresso and oyster pink |
| **Amber CRT** | Warm amber phosphor CRT |
| **ASCII** | P1 phosphor serial console |
| **Rim** | Warm black hairlines with corner ticks |
| **Darkroom** | Print-black with amber safelight |
| **High contrast** | Pure black, white and signal yellow |

</details>

---

## Quick Start (Windows)

1. **Download** `Airglow.exe` (standalone portable executable) or `Airglow-2.6.0-windows-x64-portable.zip` from the [Latest Release](https://github.com/Heavenlystorm/airglow/releases/latest).
2. **Verify (optional)** — Checksums for every release artifact are published in `SHA256SUMS.txt`.
3. **Launch** `Airglow.exe` directly — no installer or runtime required. Existing Airglow 1.x settings in `%APPDATA%\Airglow` migrate automatically into `%APPDATA%\Airglow-rs\config.json` on first run, and **Settings → Updates** keeps future releases 1-click away.

---

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `1` – `7` / `Ctrl+1` – `Ctrl+7` | Switch workspace tabs |
| `Ctrl +` / `Ctrl -` | Zoom UI scale up / down |
| `Ctrl + 0` | Reset UI scale to Auto (HiDPI) |
| `F11` | Toggle Fullscreen |
| `Shift + F11` | Toggle Theater Rig mode |
| `Ctrl + M` | Toggle Compact Companion Mini-Mode (`430×404`) |
| `Ctrl + K` | Open Command Palette |
| `Ctrl + B` | Show the full sidebar (narrow windows) / fold it to the icon rail |
| `?` / `Ctrl + /` | Open Keyboard Shortcuts sheet |
| `↑` / `↓` / `Enter` | Navigate &amp; run Command Palette item |
| `Ctrl + Z` / `Ctrl + Y` | Studio Undo / Redo (30 steps) |
| `Esc` | Close active overlay |

---

<details>
<summary><strong>Workspace Architecture (2-crate Rust workspace)</strong></summary>

<br />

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
│       ├── updates.rs      # GitHub Releases auto-updater with SHA-256 verification & self-swap
│       └── system.rs       # Win11 DWM titlebar tinting, autostart, RGB conflict detection & diagnostics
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
        ├── views_palette.rs    # Command Palette (Ctrl+K), Keyboard Shortcuts sheet & Compact Mini-Mode
        └── tray.rs             # Dynamic live-tinted Windows system tray (tray-icon + muda)
```

</details>

---

## Building from Source (Windows)

Requires **Rust 1.90+** (Edition 2024 via `rustup`) and the MSVC toolchain.

```powershell
# Run Clippy with warnings denied
cargo clippy --workspace --all-targets -- -D warnings

# Run the full test suite
cargo test --workspace

# Build optimized standalone release binary (no console window)
cargo build --release -p airglow-ui
```

The standalone executable is written to `target/release/airglow-ui.exe` (rename or copy as `Airglow.exe`). Configuration is stored in `%APPDATA%\Airglow-rs\config.json`.

### Localhost IPC & Environment Variables

- **Localhost IPC (`127.0.0.1:17421`)** — Loopback-only HTTP/1.1 JSON API (`GET /status`, `POST /preset`, `POST /palette`, `POST /mode`) for external local integrations. To prevent cross-origin or DNS-rebinding abuse, requests must carry a loopback `Host` header, must not include an `Origin` header, must use `Content-Type: application/json` for `POST` requests, and must authenticate with `Authorization: Bearer <token>` using the per-install token stored in `%APPDATA%\Airglow-rs\ipc.token`. The IPC server can be disabled in **Settings** (`ipc_enabled`).
- **`AIRGLOW_NO_HARDWARE`** — Set to any non-empty value other than `0` (e.g. `AIRGLOW_NO_HARDWARE=1`) for headless, test, or UI snapshot runs. Disables both physical hardware output (USB HID / OpenRGB) **and** the localhost IPC server (`127.0.0.1:17421`) so preview instances do not contend with a live installation.

---

## License

MIT — see [LICENSE](LICENSE).

<div align="center">
  <br />
  <sub>
    <a href="https://airglowrgb.com/">airglowrgb.com</a>
    &nbsp;·&nbsp;
    <a href="https://airglowrgb.com/supported-hardware/">Supported Hardware</a>
    &nbsp;·&nbsp;
    <a href="https://airglowrgb.com/fan-control/">Fan Control</a>
    &nbsp;·&nbsp;
    <a href="https://airglowrgb.com/download/">Download</a>
    &nbsp;·&nbsp;
    <a href="https://github.com/Heavenlystorm/airglow/releases">Releases</a>
    &nbsp;·&nbsp;
    <a href="LICENSE">MIT License</a>
  </sub>
</div>
