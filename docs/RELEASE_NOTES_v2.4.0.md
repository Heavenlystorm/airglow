# Airglow 2.4.0 — Nightlight

Airglow 2.4.0 is a new look and a new way to get around. A new default design, **Nightlight**, lets your lights set the colour of the app. A grouped sidebar replaces the top bar on every design, and the whole interface is calmer: fewer outlines, fewer shouting labels, and names that match what you clicked.

## Nightlight, the new default design

- **Lit by your rig.** Nightlight takes its accent colour from what your lights are showing. Buttons, toggles, sliders, the active page, fan curves and charts all follow it. The colour is tuned for legibility: very dark or washed-out colours are lifted, white and grey fall back to Nightlight's ember, and every change fades over about 400 ms instead of snapping. Pick **Match my lights** or any fixed accent in **Settings → Appearance**.
- **Calm surfaces.** Cards sit on an ink-violet ground and separate by tone, not by outlines, gradients or drop shadows. Outlines appear only where they mean something: selection, focus and edit mode.
- **Clear feedback.** Every button, tab and row has three distinct states. Hover lifts it one tone, pressing sinks it, and a selected item takes a wash of the accent.
- **Instrument numerals.** Readings and data labels use Bahnschrift instead of a code font, so numbers read like a gauge rather than a terminal.

Existing installs keep the design you chose. Switch to Nightlight in **Settings → Appearance → Designs**.

## A sidebar you can find things in

- **Grouped navigation.** Pages are grouped by what they control: **Light** (Overview, Lighting, Studio), **Air** (Fans, Automations) and **Rig** (Devices, Settings). The active page carries an accent marker.
- **Profile switcher.** The current profile sits at the top of the sidebar. Click it to switch profiles from any page.
- **Search, readouts and the lights switch** are always in the same place: search (`Ctrl+K`) under the profile, live CPU and GPU temperatures plus the lights on/off switch at the bottom.
- **Folds for narrow windows.** Below about 1180 px the sidebar becomes an icon rail with labelled tooltips. Click the logo or press `Ctrl+B` to show the full sidebar over the page. On wide windows `Ctrl+B` pins the rail.
- **Settings sections live in the sidebar** instead of a second sidebar inside Settings. On the rail they appear as a strip at the top of the page.

## Calmer everywhere

- Around 50 all-caps section labels are now plain sentence-case titles ("Fan and pump channels", "Noise and safety", "Accent colour").
- Page titles match the sidebar: "Cooling Cockpit" is now **Fans**, "Smart Rules Studio" is now **Automations**, "Lighting Stage" is now **Stage**.
- Status tags read like words ("Running", "Waiting", "Off") instead of codes, and button labels use sentence case.
- Colour swatches wrap in narrow windows instead of clipping, and the Appearance header only shows Firefly's dusk artwork on Firefly.

## For developers

Preview builds can now run beside an installed Airglow without touching it:

- `AIRGLOW_NO_HARDWARE=1` turns off every hardware write (USB lighting, fan duty, OpenRGB, LibreHardwareMonitor fan targets) while keeping read-only telemetry.
- `AIRGLOW_INSTANCE_TAG=<name>` gives the preview its own single-instance lock.
- `AIRGLOW_DEV_SNAPSHOT=<file.bmp>` captures the window once it settles and exits.

## Downloads

- **`Airglow.exe`** — Standalone portable Windows x64 executable.
- **`Airglow-2.4.0-windows-x64-portable.zip`** — Portable archive with `Airglow.exe`, `airglow.ico`, `README.md` and `LICENSE`.
- **`SHA256SUMS.txt`** — SHA-256 checksums.
