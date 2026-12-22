# Airglow 3.1.0

3.1.0 is a major performance, clean-Windows compatibility, and reliability release across `airglow-core`, `airglow-setup`, and `airglow-ui`. It makes core lighting effects **3.4x faster** overall (up to **9.2x** on Aurora), cuts UI tab switching by **321x**, speeds up backdrops, stage smoothing, and Command Palette search by **2x–6.4x**, adds automatic software rendering fallback for clean Windows machines without DirectX 12 hardware, hardens setup for Entra ID / non-ASCII accounts and `.NET Framework` preflights, and fixes over a dozen latent user-facing bugs.

## Performance overhaul

- **Core effects, geometry & OpenRGB (`airglow-core`):** Reworked effect math, LUTs, and journey shaders for a **3.43x** combined speedup across all 34 effect benchmarks — including `Aurora` (**7.91x** at 120 LEDs / **9.17x** at 512 LEDs), `Heatmap` (**5.12x–6.11x**), `AbyssalReef` (**3.86x**), `Studio` (**3.50x**), `TempestNocturne` (**3.50x**), `CelestialOdyssey` (**3.19x**), `SolarGenesis` (**3.14x**), `Comet` (**2.73x**), and `Spectrum` (**2.55x**). Optimized LED matrix layout projection (**8.0x–9.0x** faster with half the allocations), OpenRGB LED packet encoding (**2.41x**), 1024-point audio FFT (**1.88x**), streaming LibreHardwareMonitor JSON parsing (**1.36x**), and CSV telemetry export (**1.30x**, single allocation).
- **UI rendering, backdrops & responsiveness (`airglow-ui`):** Added AVX2+FMA linear-to-sRGB backdrop synthesis (**2x+** faster), SIMD/vectorized stage smoothing (**3.53x–6.43x**), cached palette search (**5.05x**), faster tray mark generation (**3.69x**), zero-allocation tab switching (**321x** faster), and 228 zero-allocation style classes + `Cow`-backed `BentoSpec` cards cutting per-frame heap allocations by **11%–13%** across every view. Deferred `SetupUiState::load()` off `boot()` into an async background task so cold startup opens immediately.

## Clean Windows & standalone install hardening

- **Automatic GPU / software fallback (`airglow-ui`):** Probes DXGI adapters and dynamically tests `d3d12.dll` `D3D12CreateDevice` before window creation, automatically selecting `ICED_BACKEND=tiny-skia` on VMs, RDP sessions, Microsoft Basic Display Adapter, or DX11-only GPUs. Acquires the single-instance mutex prior to graphics probing and guides users to `ICED_BACKEND=tiny-skia` on fatal startup errors. Both `Airglow.exe` and `AirglowSetup.exe` link exclusively to inbox Windows System32 DLLs with zero external runtime dependencies.
- **Setup helper & installer (`airglow-setup` & `installer/`):**
  - Captures and forwards the pre-elevation user SID via `--user-sid` so Entra ID / AzureAD and localized or non-ASCII accounts resolve accurately across UAC elevation.
  - Adds a `.NET Framework 4.7.2+` registry preflight (`Release >= 461808`) for LibreHardwareMonitor and fails fast on standard-user accounts before stopping processes or modifying drivers.
  - Uses Unicode case folding for Windows paths and account comparisons, accepts HTTP `401` with `WWW-Authenticate` when checking LHM Basic Auth readiness, detects pending-delete PawnIO services (`DeleteFlag=1`), maps VC++ exit code `350` to reboot-required, enforces strict task removal and `stop_app` verification, trims UTF-16 length prefixes from `.lnk` targets, clamps Inno Setup's finish-page notes height across DPI scales, waits for unlocked files during uninstall, and enables TLS 1.2 + archive retries in `installer/build.ps1`.
  - Adds an in-app **Remove backend** button on the **Settings → Sensors and devices → Full install** card.

## Latent bug fixes

- **Lifecycle, tray & window bounds:** Drops tray, hotkeys, and single-instance mutex cleanly on `UpdateStatus::Restarting`; verifies the tray icon is registered in the Windows shell before minimizing to tray on close; clamps restored window rectangles against monitor right and bottom edges as well as top/left; and exits compact and theater overlay modes when navigating.
- **Honest demo/simulated indicators & controls:** Shows an explicit **Demo mode** chip on the Overview masthead and non-interactive **Simulated** fan chips when no sensor backend is connected; wires color-harmony actions into Studio layers with undo; stops Studio preview clicks from mutating active zone selection; fixes the Fans tab System Power sparkline to plot `total_power_history`; displays the configured OpenRGB `host:port`; guards keyboard shortcuts when text inputs are focused; validates automation rules with clear toast errors and converts temperature thresholds cleanly across `°C` / `°F`; and preserves all hardware thermal and BIOS/NZXT failsafe handover invariants.

## Upgrading from 3.0.3

- Update from inside the app under **Settings → Updates and about**, or run the 3.1.0 installer (`Airglow-Setup-windows-x64.exe`).
- Windows 10 (1809 or newer) or Windows 11, 64-bit.
- Airglow is unsigned, so SmartScreen may warn; verify checksums against `SHA256SUMS.txt` or attestations via `gh attestation verify <file> --owner Heavenlystorm`.

## Downloads

- `Airglow-Setup-windows-x64.exe` (also published as `Airglow-Setup-3.1.0-windows-x64.exe`): recommended full installer with Airglow, LibreHardwareMonitor 0.9.6, PawnIO 2.2.0, OpenRGB 1.1 and the Visual C++ runtime installer.
- `Airglow.exe`: standalone portable executable.
- `Airglow-Helper-windows-x64.zip`: helper pack used by portable Airglow's in-app setup, and for manual or offline setup.
- `Airglow-3.1.0-windows-x64-portable.zip`: portable archive with `Airglow.exe`, `airglow.ico`, `README.md`, `LICENSE`, the full install guide, the third-party notices and `licenses/`.
- `SHA256SUMS.txt`: SHA-256 checksums.

---

[airglowrgb.com](https://airglowrgb.com/) · [Download and install guide](https://airglowrgb.com/download/) · [Full install guide](https://github.com/Heavenlystorm/airglow/blob/v3.1.0/docs/FULL_INSTALL.md) · [Third-party notices](https://github.com/Heavenlystorm/airglow/blob/v3.1.0/THIRD_PARTY_NOTICES.md) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
