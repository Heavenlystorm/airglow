# Airglow 2.10.0

2.10.0 is a broad compatibility and reliability release built for fresh Windows PCs, mixed-brand RGB rigs, AMD/Intel/NVIDIA systems, and HiDPI or multi-monitor setups.

## Clean-machine install and safer updates

- **No extra runtime needed.** `Airglow.exe` now statically links the C runtime, so it starts on a clean Windows 10 or 11 PC without needing the Visual C++ Redistributable installed.
- **Native Windows app metadata.** The executable now embeds the Airglow icon, version details, and a Windows 10/11 Per-Monitor V2 DPI and `asInvoker` manifest.
- **Safer in-place updates.** Airglow checks that its folder is writable before downloading or restarting (preventing silent exits when run from `Program Files`), trusts Windows system root certificates alongside built-in roots for networks with HTTPS inspection, always relaunches cleanly if a swap fails, and shows any error from the last restart attempt.
- **Smarter startup and Windows integration.** Start-with-Windows checks Windows Startup Apps (`StartupApproved`) and heals stale or moved install paths without letting a temporary `.zip` or dev build overwrite a working install, rig backups follow OneDrive-redirected Desktops, Windows 10 dark titlebars repaint right away, and `lhm-auth.json` is now read from `%APPDATA%\Airglow-rs\` (with fallback to legacy `%APPDATA%\Airglow\`).

## Automatic hardware zones and OpenRGB reliability

- **Real hardware zones on first run.** Fresh installs automatically discover and build zones for connected NZXT hubs, ASUS Aura USB controllers, and OpenRGB devices with their real LED counts — no longer streaming 120 sample LEDs across every device. You can also remove zones or click **Rediscover zones** on the Devices page at any time.
- **Reliable OpenRGB Direct mode and zero HID stutter.** Airglow now parses controller modes, zones, LED counts, and serials properly, switches controllers to `Direct` mode, skips async device-list packets cleanly, respects per-zone colour order, accepts `localhost` and hostnames, avoids double-driving controllers already controlled over native USB HID, and probes OpenRGB off the HID loop so NZXT/ASUS animations never stutter when OpenRGB is closed.
- **Broader USB, Screen Ambience, and audio support.** ASUS Aura USB detection matches HID usage pages instead of a single hardcoded interface number, duplicate HID controllers are disambiguated, colour-order changes apply right away, and sleep/wake turns lights off cleanly and re-initializes Direct mode on resume. Screen Ambience backs off cleanly on lock/UAC screens, and WASAPI audio reactivity scales accurately on 96/192 kHz DACs without blocking on exit.

## Fans, LibreHardwareMonitor, and Auto-Tune across rigs

- **Fahrenheit and hotspot-safe cooling.** Temperatures reported in `°F` by LibreHardwareMonitor are now converted to `°C` automatically (fixing permanent 100% fan overrides on US setups). Emergency overrides and Auto-Tune no longer false-trigger on normal 85–100 °C AMD/RTX 30/40 GPU hotspot temperatures or Ryzen/Intel boost peaks.
- **Rock-solid LHM connection and shutdown.** Read timeouts use the full 3-second deadline, transient slow polls no longer wipe sensors offline, `http://localhost:8085` fan writes keep the matching `Host` header, stopped or `"N/A"` fans stay controllable, modern Intel/AMD iGPUs and multi-NIC rigs report accurately, LHM errors are surfaced clearly in-app, and shutdown/exit releases fan headers cleanly without hanging when LHM has already closed.
- **Auto-Tune and Thermal Recorder fixes.** Auto-Tune handles low-TDP laptops/APUs, NZXT hub 0-RPM stalls, and re-tuning cleanly, and Thermal Recorder sessions can be deleted or automatically rotated past 12 recordings.

## HiDPI, multi-monitor, and window polish

- **Fits laptops and 4K screens out of the box.** First-run window sizing clamps to the active monitor's work area (no more overflowing 1080p laptops at 125–150% DPI), Auto scaling no longer double-scales on top of Windows DPI, and saved window positions stay on-screen when monitors are disconnected or use mixed DPI scaling.
- **Lower laptop battery draw and visible crash reporting.** Airglow prefers low-power/integrated GPUs (`WGPU_POWER_PREF=low`), handles cross-UAC single-instance wake-up cleanly, verifies the tray icon before hiding in `--background` mode, and shows a native dialog if a fatal startup error occurs.

## Downloads

- **`Airglow.exe`**: standalone portable Windows x64 executable.
- **`Airglow-2.10.0-windows-x64-portable.zip`**: portable archive with `Airglow.exe`, `airglow.ico`, `README.md` and `LICENSE`.
- **`SHA256SUMS.txt`**: SHA-256 checksums.

---

**Website & guides:** [airglowrgb.com](https://airglowrgb.com/) · [Download & install guide](https://airglowrgb.com/download/) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
