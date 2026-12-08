# Airglow 2.7.0 — Diffused Light

Airglow 2.7.0 redraws the lighting canvas so your rig looks lit rather than dotted, makes the sidebar easier to read, and adds another round of fan and config safety fixes. It follows [2.6.2](https://github.com/Heavenlystorm/airglow/releases/tag/v2.6.2).

## A lighting canvas that glows

- **Fan rings light up as continuous rings.** Each ring blends colour from LED to LED and throws a soft glow into the fan, like a real RGB fan behind a diffuser.
- **Strips are light tubes.** Neighbouring LEDs join into one glowing strip with soft ends instead of a row of separate dots.
- **Smooth glow everywhere.** Glows now fade out evenly instead of in visible rings, and the faint ghost circles in the stage's side wings are gone.
- **Colours flow at 60 FPS.** The canvas glides between the engine's frames, so effects move smoothly on the Overview, Lighting page, Theater and mini window. With Motion set to Off it shows each frame as it arrives.
- Works in every design and rig style (Living, Architectural, Minimal), with or without LED bloom. Rendering stays light: long strips are drawn in a few strokes and dense zones skip per-LED glows.

## Easier-to-read sidebar

- Navigation labels use Geist Medium at a slightly larger size and brighter ink, group labels are bolder, and the CPU/GPU readings use Regular instead of Light. Small text no longer looks thin on 100% scaling.

## Narrow windows

- The effect panel's on/off switch no longer shrinks to a sliver; long effect names wrap instead.
- Devices: the RGB / Identify / Setup buttons keep their size on every zone row, and the summary cards' status tags stay on one line inside the card.

## Fan and config safety

- **Hub fans are never left on a frozen duty.** When Airglow quits, its hardware thread stops or the engine stops unexpectedly, NZXT hub fans are set to at least 60% (or their current speed, if higher) before Airglow lets go.
- **Stalled sensors are noticed.** If temperature readings stop arriving for 8 seconds, fans hold their speed instead of following the last (stale) temperatures, and the activity log says so.
- **LibreHardwareMonitor reads are bounded** in size and time, so a misbehaving program on the LHM address can no longer stall sensor polling or grow memory.
- **A missing or empty fan curve no longer pins fans at 50%.** Configs and backups are repaired on load, and a preset or automation that names a deleted curve falls back to your active curve, then Balanced.
- **Your config is protected from a locked-file start.** If `config.json` is briefly locked at startup (sync, backup or antivirus tools), Airglow retries; if it still can't read it, the file is backed up before anything is saved, and never overwritten with defaults while unreadable.
- Cooling recorder checkpoints are written as compact JSON, so long recordings save faster.

## Downloads

- **`Airglow.exe`** — Standalone portable Windows x64 executable.
- **`Airglow-2.7.0-windows-x64-portable.zip`** — Portable archive with `Airglow.exe`, `airglow.ico`, `README.md` and `LICENSE`.
- **`SHA256SUMS.txt`** — SHA-256 checksums.

---

**Website & guides:** [airglowrgb.com](https://airglowrgb.com/) · [Download & install guide](https://airglowrgb.com/download/) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
