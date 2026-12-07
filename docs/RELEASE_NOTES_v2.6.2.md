# Airglow 2.6.2 — Fan Safety & Reliability

Airglow 2.6.2 is a safety and robustness release following [2.6.1](https://github.com/Heavenlystorm/airglow/releases/tag/v2.6.1), based on a full code audit.

## Fan safety

- **Losing sensor data no longer slows your fans.** When temperatures disappear (LibreHardwareMonitor crashes or is closed), the fans now hold their current speed (never below the failsafe duty) instead of ramping down to it.
- **The 90 °C override now covers the hub's fans.** Previously it only reached LibreHardwareMonitor channels; hub fans kept following a coolant-only (or CPU/GPU-only) curve while another component overheated.
- **Simulated demo temperatures never drive real fans.** Demo readings shown before LibreHardwareMonitor first connects are for the interface only; fans use the failsafe until real readings arrive.
- **Bulk "Airglow Curve" no longer takes over pumps.** The fan-control master switch skips pump channels.
- **Fan duty is re-sent after a USB reset or resume,** and a controller that missed an update is retried instead of being forgotten.
- `fan_max_step` is now kept within 1–25 so a hand-edited `0` cannot freeze fan speed.

## Crashes, security and updating

- **Fixed a crash** when a non-ASCII hex colour such as `#ö1` was typed or pasted into a hex colour field.
- **Rig backups can no longer redirect Airglow.** Importing a backup now keeps your own LibreHardwareMonitor URL, OpenRGB host/port and IPC setting, so a shared file cannot send your LHM login to another machine.
- **In-app updates work with non-ASCII install paths** (for example `C:\Users\Jürgen`). The update script is now written as UTF-8 with a BOM; before, the app could quit without installing or restarting.
- The IPC end-to-end test no longer races the debounced config save on slow CI runners.

## Downloads

- **`Airglow.exe`** — Standalone portable Windows x64 executable.
- **`Airglow-2.6.2-windows-x64-portable.zip`** — Portable archive with `Airglow.exe`, `airglow.ico`, `README.md` and `LICENSE`.
- **`SHA256SUMS.txt`** — SHA-256 checksums.

---

**Website & guides:** [airglowrgb.com](https://airglowrgb.com/) · [Download & install guide](https://airglowrgb.com/download/) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
