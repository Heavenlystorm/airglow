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

<img src="docs/screenshots/overview.png" alt="Airglow 2.8.0 Overview in the Nightlight design on the author's PC: the lighting canvas glowing pink with the Gradient effect across 12 zones, live processor and graphics temperature and load graphs, CPU and GPU power, the Tuned case-fan curve at 20 %, memory and drive readings" width="100%" />

<em>Not a mock-up. This is my own desk on an ordinary day: Gradient drifting across 12 zones and 236 LEDs, the CPU idling in the high forties, and the case fans holding a near-silent 20 % on the Tuned curve.</em>

</div>

<br />

<div align="center">

| Cold Startup | Active Lighting | System Tray Idle | Portable Binary |
| :---: | :---: | :---: | :---: |
| **`~600–700 ms`** | **`~1% CPU`** *(236 LEDs @ 30 FPS)* | **`~0.23% CPU`** | **`~24 MB .exe`** *(zero WebView2)* |

</div>

<br />

> Your PC already glows. Airglow makes it feel like it was meant to.
>
> It lives in the tray and keeps the room right: the lights in the colour you chose, the fans as quiet as the heat allows, every temperature one glance away. No account, no subscription, no browser engine hiding underneath. One small executable that talks to your controllers over USB, and to the rest through OpenRGB and LibreHardwareMonitor.

---

## What's New in 2.8.0

> [!TIP]
> **Airglow 2.8.0 tunes your fans for you.** Read the [v2.8.0 Release Notes](docs/RELEASE_NOTES_v2.8.0.md), or grab `Airglow.exe` from [Latest Releases](https://github.com/Heavenlystorm/airglow/releases/latest).

- **Fan auto-tune.** Start it on the Fans page, then play a game or run a benchmark. Airglow finds where each fan with a speed reading stops and restarts, and the speed above which more airflow stops paying off.
- **A Tuned curve you apply yourself.** The proposal shows dashed on the chart and is saved as **Tuned** next to Silent, Balanced and Performance, including in the tray.
- **Safe by design.** The run stops at 85 °C or on sensor loss, pauses if your game closes, and always hands the fans back to your own curve.

<details>
<summary><strong>Earlier releases</strong></summary>

<br />

| Version | In one line |
| --- | --- |
| [2.7.1](docs/RELEASE_NOTES_v2.7.1.md) | Screen ambience on its own thread, and configs repaired instead of reset |
| [2.7.0](docs/RELEASE_NOTES_v2.7.0.md) | Diffused-light canvas with a 60 FPS colour glide, plus fan and config safety |
| [2.6.2](docs/RELEASE_NOTES_v2.6.2.md) | Fans hold their speed when sensors drop out; 90 °C override covers hub fans |
| [2.6.1](docs/RELEASE_NOTES_v2.6.1.md) | Accurate NZXT colour order and zones matched by id |
| [2.6.0](docs/RELEASE_NOTES_v2.6.0.md) | Four multi-minute Lighting Journeys and the authenticated localhost IPC |
| [2.5.1](docs/RELEASE_NOTES_v2.5.1.md) · [2.5.0](docs/RELEASE_NOTES_v2.5.0.md) | Aurora design, Geist type and the motion system |
| [2.4.0](docs/RELEASE_NOTES_v2.4.0.md) | Nightlight design and the grouped sidebar |
| [2.3.0](docs/RELEASE_NOTES_v2.3.0.md) | GPU, CPU and memory efficiency overhaul |
| [2.2.0](docs/RELEASE_NOTES_v2.2.0.md) – [2.2.3](docs/RELEASE_NOTES_v2.2.3.md) | Low-GPU Overview, tray lifecycle, global hotkeys, updater fixes |
| [2.1.0](docs/RELEASE_NOTES_v2.1.0.md) | HiDPI scaling, Bento Overview, Theater mode and the verified updater |
| [2.0.0](docs/RELEASE_NOTES_v2.0.0.md) | The native Rust rewrite |

All downloads live on the [Releases](https://github.com/Heavenlystorm/airglow/releases) page.

</details>

---

## A Walk Through My Rig

Every picture below was taken from the Airglow I use every day — the released 2.8.0 build on my own PC, with real sensors, real fans and real LEDs. No demo data, no staged config. The rig: Ryzen 7 9800X3D, RTX 5080, an NZXT Control Hub and ASUS Aura on USB, and a Keychron K2 HE through OpenRGB.

### Lighting — paint the whole case

*One calm colour, a slow gradient, or a three-and-a-half-minute journey from a deep-sea reef to a solar sunrise.*

<a href="docs/screenshots/lighting.png"><img src="docs/screenshots/lighting.png" alt="Airglow Lighting page: the rig stage with 12 zones and 236 LEDs at 30 FPS, a zone filter bar, 20 effect tiles with Gradient selected, saved profiles, and a colour wheel with primary and secondary colours, speed, direction and brightness" width="100%" /></a>

- **20 live effects**, from *Solid* and *Rainbow wave* to *Screen ambience* (your desktop's colours on your case), *Music spectrum* and *Music pulse*, and four multi-minute **Lighting Journeys** told in five acts.
- **Aim it anywhere.** Light the whole rig or a single zone — CPU cooler, an ARGB header, the GPU, the keyboard.
- **Colour that glides.** A 350 ms crossfade between looks, a colour wheel with swatches and harmonies, and profiles you can save in one click.

### Fans — quiet until it matters

*My case fans sit at 20 % and barely whisper. The curve only starts climbing once the hotter of CPU and GPU passes 60 °C.*

<a href="docs/screenshots/fans.png"><img src="docs/screenshots/fans.png" alt="Airglow Fans page: the Tuned fan curve holding 20 % up to 60 °C and rising to 100 % near 80 °C over cool, nominal, warm and critical bands, seven Nuvoton fan channels, Ryzen 7 9800X3D, RTX 5080 and system power readings, the auto-tune card, thermal recorder and noise and safety settings" width="100%" /></a>

- **Draw the curve you want.** Drag points, double-click to add one, follow CPU, GPU, coolant or whichever is hotter, and switch between Silent, Balanced, Performance and Tuned.
- **Auto-tune** learns where your fans stall and where extra speed stops helping, under your own game load, then hands you a quiet curve to apply.
- **Guardrails that never sleep.** A 20 % anti-stall floor, a 90 °C jump to full speed, adjustable hysteresis so fans don't hunt, and a thermal recorder that exports CSV.

<table>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/screenshots/studio.png"><img src="docs/screenshots/studio.png" alt="Airglow Studio: the Kiln Ember look built from a Gradient layer and a Breathing layer in Screen blend mode, with a real-rig preview, blend modes, colour wheel, speed and music reactivity sliders and curated colour palettes" width="100%" /></a>
      <h3>Studio — layer light like paint</h3>
      <p><em>Kiln Ember: a warm gradient with a slow breath screened over it at 38 %.</em></p>
      <p>Stack visual and music-reactive layers with <code>Normal</code>, <code>Add</code>, <code>Screen</code> and <code>Multiply</code> blends, curated palettes and undo/redo. The preview runs on the real rig layout; press <strong>Use on my lights</strong> when it feels right.</p>
    </td>
    <td width="50%" valign="top">
      <a href="docs/screenshots/devices.png"><img src="docs/screenshots/devices.png" alt="Airglow Devices page: two USB controllers (ASUS AURA LED Controller and NZXT Control Hub), two OpenRGB controllers (Gigabyte GeForce RTX 5080 and Keychron K2 HE), 236 LEDs, 227 live sensors, the zone list with colour order and identify buttons, and the conflict guard showing all clear" width="100%" /></a>
      <h3>Devices — everything it found</h3>
      <p><em>Two controllers over USB, two through OpenRGB, 236 LEDs and 227 live sensors. Nothing else fighting for the lights.</em></p>
      <p>Native, driverless USB HID for <strong>NZXT HUE 2 / Control Hub</strong> and <strong>ASUS Aura</strong>, the OpenRGB SDK for everything else, per-zone colour order with an <strong>Identify</strong> test, and a conflict guard that spots iCUE, Armoury Crate and friends.</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/screenshots/automations.png"><img src="docs/screenshots/automations.png" alt="Airglow Automations page: recipe cards for Sunset dim, Gaming boost, Quiet when idle and Thermal boost, three prioritised rules, a new-rule builder and the live status panel" width="100%" /></a>
      <h3>Automations — let the evening take over</h3>
      <p><em>Lights out at eleven. The Gaming profile the moment Cyberpunk launches. Full airflow when things run hot.</em></p>
      <p>Rules react to the time, a running app, idle time, a locked screen or a temperature, and can switch a profile, dim, turn the lights off or change the fan curve. The highest-priority rule wins and everything returns cleanly when it ends.</p>
    </td>
    <td width="50%" valign="top">
      <a href="docs/screenshots/settings.png"><img src="docs/screenshots/settings.png" alt="Airglow Settings, Appearance section: Nightlight design in use with the accent matching the lights, saved looks, interface scale, motion, UI frame rate, rig style and the design gallery" width="100%" /></a>
      <h3>Appearance — make it yours</h3>
      <p><em>Nightlight borrows its accent from whatever colour the rig is showing, so the window always matches the case.</em></p>
      <p>15 designs from frosted Aurora to an ASCII serial console, accent colours or your own <code>#HEX</code>, saved looks, HiDPI scaling, motion that follows Windows, and a frame-rate cap down to 15 FPS.</p>
    </td>
  </tr>
</table>

<table>
  <tr>
    <td width="36%" valign="top">
      <a href="docs/screenshots/compact.png"><img src="docs/screenshots/compact.png" alt="Airglow compact window: a small rig preview, Gradient brightness at 100 %, profile buttons, fan presets with Tuned selected, a sleep timer and live power of 154 W" width="100%" /></a>
    </td>
    <td width="64%" valign="top">
      <h3>Compact — small enough to leave open</h3>
      <p><em>The whole rig in a window the size of a coaster.</em></p>
      <p><code>Ctrl+M</code> folds Airglow into a <code>430×404</code> companion: live rig preview, brightness, your profiles, fan presets, a sleep timer and the power your PC is drawing right now. <code>Ctrl+M</code> again opens it back up.</p>
      <p>Close the window and Airglow keeps running in the tray, where its menu holds your profiles, effects, brightness and fan curves.</p>
    </td>
  </tr>
</table>

---

## Under the Hood

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>Light</h3>
      <ul>
        <li><strong>20 effects</strong> — <em>Solid</em>, <em>Breathing</em>, <em>Colour cycle</em>, <em>Rainbow wave</em>, <em>Gradient</em>, <em>Comet</em>, <em>Aurora</em>, <em>Firefly swarm</em>, <em>Meteor shower</em>, <em>Heat map</em>, <em>Temperature</em>, <em>Screen ambience</em> (Win32 GDI), <em>Music spectrum</em> and <em>Music pulse</em> (WASAPI loopback FFT), <em>Studio layers</em>, <em>Off</em>, and four Lighting Journeys: <em>Celestial odyssey</em>, <em>Abyssal reef</em>, <em>Tempest nocturne</em>, <em>Solar genesis</em>.</li>
        <li><strong>Studio compositor</strong> with four blend modes, 30-step undo, a 24-band EQ and real-rig preview on its own thread.</li>
        <li><strong>Diffused-light canvas</strong> — fan rings glow as continuous rings and strips as soft light tubes, gliding at 60 FPS between engine frames.</li>
      </ul>
    </td>
    <td width="50%" valign="top">
      <h3>Air</h3>
      <ul>
        <li><strong>Fan curves</strong> per channel (<em>Curve / Steady / Auto</em>) through LibreHardwareMonitor, with thermal bands, hover probes and <code>0–8 °C</code> hysteresis.</li>
        <li><strong>Auto-tune</strong> that stops at 85 °C or on sensor loss and always restores your own curve.</li>
        <li><strong>Safety first</strong> — 20 % anti-stall floor, 90 °C emergency override, fans that hold their speed if sensors drop out, and hub fans parked at a safe speed when Airglow stops.</li>
      </ul>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>Rig</h3>
      <ul>
        <li><strong>Native USB HID</strong> for NZXT HUE 2 / Control Hub and ASUS Aura, plus an <strong>OpenRGB SDK</strong> client for GPUs, keyboards and the rest.</li>
        <li><strong>222+ sensors</strong> from LibreHardwareMonitor, searchable and pinnable to the Overview.</li>
        <li><strong>Rig backups</strong> as JSON, automatic migration from Airglow 1.x, and config repair that fixes one bad setting instead of resetting everything.</li>
      </ul>
    </td>
    <td width="50%" valign="top">
      <h3>Desk</h3>
      <ul>
        <li><strong>Bento Overview</strong> with drag-and-drop tiles, resizable from <code>1×1</code> to <code>4×3</code>, across multiple workspaces.</li>
        <li><strong>Tray, hotkeys and Theater mode</strong> — a live-tinted tray icon, global hotkeys (<code>Ctrl+Alt+Shift+L / P / A</code>) and a full-screen rig view on <code>Shift+F11</code>.</li>
        <li><strong>Updates you can trust</strong> — Stable and Beta channels, verified against <code>SHA256SUMS.txt</code> before the one-click restart.</li>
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

1. **Download** `Airglow.exe` (standalone portable executable) or `Airglow-2.8.0-windows-x64-portable.zip` from the [Latest Release](https://github.com/Heavenlystorm/airglow/releases/latest).
2. **Verify (optional)** — Checksums for every release artifact are published in `SHA256SUMS.txt`.
3. **Launch** `Airglow.exe` directly — no installer or runtime required. Existing Airglow 1.x settings in `%APPDATA%\Airglow` migrate automatically into `%APPDATA%\Airglow-rs\config.json` on first run, and **Settings → Updates** keeps future releases one click away.

> [!NOTE]
> Fan control and most sensors come from [LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor) with its web server on. GPUs, keyboards and other devices without a native driver light up through [OpenRGB](https://openrgb.org/) with its SDK server running.

---

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `1` – `7` / `Ctrl+1` – `Ctrl+7` | Switch pages |
| `Ctrl +` / `Ctrl -` | Zoom UI scale up / down |
| `Ctrl + 0` | Reset UI scale to Auto (HiDPI) |
| `F11` | Toggle Fullscreen |
| `Shift + F11` | Toggle Theater Rig mode |
| `Ctrl + M` | Toggle the Compact window (`430×404`) |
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
