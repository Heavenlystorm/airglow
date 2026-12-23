# Airglow 3.1.2

3.1.2 adds a user-configurable **Minimum fan speed** option (`0%–20%`), allowing curves and fixed-duty fan channels to scale all the way down to **0% (Zero-RPM)** while keeping **20%** as the safe anti-stall default and preserving all sensor-loss, exit/crash, and emergency thermal overrides.

## Fan control & cooling

- **Configurable minimum fan speed down to 0% (`airglow-core` & `airglow-ui`):**
  - Added `fan_min_duty` (`0%–20%`, default `20%`) to `AppSettings` with a **Minimum fan speed** slider in both **Fans → Noise and safety** and **Settings → Lighting and cooling → Cooling**, complete with Zero-RPM / custom-floor status badges and liquid-pump / fan-stall guidance when lowered below `20%`.
  - Updated the interactive `FanCurveCanvas` (mouse/touch drag, double-click point creation, keyboard arrow nudging, and dynamic shaded stall-protection band) and per-channel **Steady** fixed-duty sliders to range down to `fan_min_duty` (`0%` when Zero-RPM is enabled).
  - Updated curve interpolation, acoustic ramp limiting (`FanRamp`), LibreHardwareMonitor motherboard PWM header writes (`LhmFanController`), and NZXT USB HID fan packets to honor `fan_min_duty` down to `0%`, and extended **Fan Auto-Tune**'s RPM sweep below `20%` (`15%`, `10%`, `5%`) whenever a sub-20% floor is configured.
  - Paused spinning fan animations on the Overview case-fans tile and 3D Rig Stage when fan duty reaches `0%` (and simulated `0 RPM` at `0%` in Demo mode).
- **Unchanged thermal & crash safety guardrails:**
  - Sensor-loss failsafe (`temp == None`) still enforces at least `20%` (`MIN_FAN_DUTY`) and holds current speed (`hold_when_blind`), crash/shutdown handovers still release motherboard headers to BIOS Auto or park NZXT hubs at `≥ 60%`, and emergency thermal ceilings (`95 °C` CPU/GPU core, `108 °C` GPU hotspot, `55 °C` coolant) still jump immediately to `100%` with zero ramp lag.

## Upgrading from 3.1.1

- Update from inside the app under **Settings → Updates and about**, or run the 3.1.2 installer (`Airglow-Setup-windows-x64.exe`).
- Windows 10 (1809 or newer) or Windows 11, 64-bit.
- Airglow is unsigned, so SmartScreen may warn; verify checksums against `SHA256SUMS.txt` or attestations via `gh attestation verify <file> --owner Heavenlystorm`.

## Downloads

- `Airglow-Setup-windows-x64.exe` (also published as `Airglow-Setup-3.1.2-windows-x64.exe`): recommended full installer with Airglow, LibreHardwareMonitor 0.9.6, PawnIO 2.2.0, OpenRGB 1.1 and the Visual C++ runtime installer.
- `Airglow.exe`: standalone portable executable.
- `Airglow-Helper-windows-x64.zip`: helper pack used by portable Airglow's in-app setup, and for manual or offline setup.
- `Airglow-3.1.2-windows-x64-portable.zip`: portable archive with `Airglow.exe`, `airglow.ico`, `README.md`, `LICENSE`, the full install guide, the third-party notices and `licenses/`.
- `SHA256SUMS.txt`: SHA-256 checksums.

---

[airglowrgb.com](https://airglowrgb.com/) · [Download and install guide](https://airglowrgb.com/download/) · [Full install guide](https://github.com/Heavenlystorm/airglow/blob/v3.1.2/docs/FULL_INSTALL.md) · [Third-party notices](https://github.com/Heavenlystorm/airglow/blob/v3.1.2/THIRD_PARTY_NOTICES.md) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
