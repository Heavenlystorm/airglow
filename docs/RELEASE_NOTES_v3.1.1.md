# Airglow 3.1.1

3.1.1 is a comprehensive thermal-safety, stability, setup, and UI hardening release across `airglow-core`, `airglow-setup`, `airglow-ui`, and the installer, resolving over 40 verified edge cases and adding 160+ regression tests.

## Thermal safety, hardware & sensor telemetry

- **Multi-GPU, dual-CCD & multi-NVMe thermal selection (`airglow-core`):** Breaks equal-rank sensor ties in `BestPick` by selecting the hottest reading instead of locking onto the first matched device, ensuring secondary GPUs, hotter CPU CCDs, and secondary NVMe drives drive fan curves and trigger the `95 °C` core / `108 °C` hotspot emergency overrides. Filters silicon die sensors (`cpu_temp`, `gpu_temp`, `gpu_hotspot`) to plausible physical bounds (`1..=150 °C`) so `0.0 °C` sleeping Optimus dGPUs (D3cold) and `215–255 °C` SMBus glitches do not skew curves or peak trackers.
- **Graceful fan handover across process stops, sleep/resume & crashes:**
  - `AirglowSetup` (`--stop-app`, `--install`, `--uninstall`) now requests a graceful `WM_CLOSE` exit before falling back to `TerminateProcess`, and the installer uses scoped `AirglowSetup.exe --stop-app` even on fresh installs so motherboard Super I/O PWM headers (`value=null`) and NZXT USB fan hubs (`>= 60%`) hand over cleanly instead of remaining latched at idle duty.
  - Invokes `emergency_fan_handover()` at the top of the global panic hook *before* showing any modal crash dialog, adds `SensorShutdownGuard` + worker liveness monitoring, cancels active Auto-Tune runs and releases fans on `SystemSuspend`, and holds failsafe duty on `SystemResume` until fresh post-wake telemetry arrives.
  - Preserves known LHM fan targets across offline reconnects (eliminating spurious `value=null` blips), immediately re-sends duties after `< 4 s` LHM restarts (`recovered_from_miss`), ignores cached grace-window RPMs during Auto-Tune stall detection, syncs `FanRamp` during active Auto-Tune runs, and prevents `TempSource::Liquid` from feeding CPU/GPU silicon temperatures into `20..50 °C` coolant curves while remapping silicon presets smoothly across coolant temperatures.
- **International LHM parsing, `FastLhmParser` escapes, USB/OpenRGB & WASAPI (`airglow-core`):**
  - Decodes JSON `\uXXXX` escapes inside `FastLhmParser` `"Value"` strings (`"\u2014"` / `"NaN \u00b0C"` / `"\u2212"`) identically to `serde_json`, supports international integer RPM thousands separators (`.`, `,`, space, NBSP, NNBSP, `'`) and European 3-decimal comma sensors (`A`, `GB`, `MB/s`, `W`, Factor), and strips UTF-8 BOMs from `lhm-auth.json` and `ipc.token`.
  - Prevents cross-family positional zone hijacking when all zones of one controller are removed, zeroes trailing SRAM LEDs when shrinking or removing ASUS Aura / NZXT zones, resamples routed OpenRGB zones, and detects Windows 11 native **Dynamic Lighting** (`AmbientLightingEnabled`) conflicts.
  - Validates WASAPI `n_block_align` / channel counts against buffer bounds, clamps float32 PCM samples before the 1024-point FFT so extreme driver spikes cannot poison auto-gain peaks with `INFINITY` / `NaN`, uses `EnumDisplayMonitors` physical bounds for `display == 1` Screen Ambience, and supports independent per-zone multi-display `Screen` overrides.

## State, automations, migration & updater

- **Automations & manual control harmony (`airglow-core` & `airglow-ui`):** Manual lighting and fan actions temporarily snooze the active automation winner until its trigger resets (preventing `TogglePower` toast loops and accidental edits to an automation's fan curve, with an explicit override banner on the Fans tab); skips rules referencing deleted fan curves so lower-priority thermal rules still fire; normalizes `AppRunning` paths/quotes/missing `.exe` suffixes; and masks high `TimeWindow` weekday bits.
- **Config normalization, 1.x migration, IPC & self-updater (`airglow-core`):**
  - Normalizes `scene`, `presets`, `studio_effects`, `automations`, and `ZoneLayout` float/LED bounds on config load (preventing AVX2 `i32 as u8` pixel wraparound on out-of-range brightness/opacity), collapses 2-round tagged-enum config repairs into 1 round (`MAX_CONFIG_REPAIRS = 256`) with `4 MiB` file caps and Windows rename retries, and reverts unconfirmed `TryPreset` trials before saving unrelated edits on exit.
  - Restores migrated Airglow 1.x Overview dashboards and links `"fx:<id>"` custom Studio layer stacks across scenes, presets, and zone overrides.
  - Eliminates a deterministic UTF-8 mid-codepoint panic (`abs + 1`) during `ExportDiagnostics` on non-ASCII Windows usernames/PC names, redacts URL credentials and JSON map keys, expands `REG_EXPAND_SZ` autostart entries, and blocks `%TEMP%`/archive-preview autostart registration.
  - Replies immediately to localhost IPC mutations (fixing a 2 s shutdown deadlock), rejects duplicate `Host`/`Content-Length` + `Transfer-Encoding` smuggling headers, persists GitHub ETag caches to disk, forwards startup flags (`--background`, `--minimized`) across self-update restarts, and supports UAC-elevated swap updates for `Program Files` installations.

## Setup helper, installer & interface

- **Tray, Remove backend & touch/keyboard accessibility (`airglow-ui`):**
  - Verifies Windows tray registration via `Shell_NotifyIconW(NIM_MODIFY)` instead of `Shell_NotifyIconGetRect == S_OK`, fixing false tray-missing exits on Windows 10 when the icon sits inside the closed `^` overflow flyout and re-pushing live icon/tooltip state after `explorer.exe` restarts.
  - Gives **Remove backend** dedicated uninstall copy/toasts, skips post-install endpoint restoration, offloads status refreshes to `spawn_blocking`, falls back to cached/downloaded helper packs when `extracted/` was cleaned, and deduplicates PawnIO reboot notes.
  - Adds touchscreen (`Event::Touch`) and keyboard (`Tab` / `Space` / `Enter` / Arrow nudging / origin-reverting `Escape`) support across `PillToggle`, `GlassSensorList`, `FanCurveCanvas`, `CaseStageCanvas`, and `ColorWheelCanvas`; fixes `text_input_focused` `Escape`/validation transitions, `BentoGrid` non-edit corner hit-testing, outer-frame taskbar clamping, triple-4K negative monitor coordinates, `--minimized` startup, Studio rapid undo/selection sync, Command Palette keyboard scrolling, `°F` sensor picker & count-up offsets, and >420 W power graphs.
- **Clean-Windows & enterprise setup hardening (`airglow-setup` & `installer/`):**
  - Distinguishes VC++ exit code `350` (`ERROR_FAIL_NOACTION_REBOOT`) from installed-pending-reboot codes (`3010`/`1641`) so `Airglow OpenRGB` is never registered without `MSVCP140.dll`, and forwards `--force-vcredist` across UAC.
  - Preflights standard (non-admin) accounts on the un-elevated token (covering Entra ID / AzureAD and nested Active Directory groups) before UAC or creating `%ProgramFiles%\Airglow\Backend`, binds `--user-sid` only to matching `--user` targets, reads full SemVer `ProductVersion` resources so pre-release helpers (`-beta` / `-rc`) never loop on **Update backend**, preserves piped stdout in `AirglowSetup.exe --status`, handles `\\?\UNC\` paths and SSD profile mount points, blocks `%ProgramData%` elevated outputs, stages PawnIO with an admin-only DACL, runs tasks at normal priority (`<Priority>5</Priority>`), and hardens `.lnk`, `LibreHardwareMonitor.config` XML, Inno Setup silent uninstalls, and CI smoke checks.

## Upgrading from 3.1.0

- Update from inside the app under **Settings → Updates and about**, or run the 3.1.1 installer (`Airglow-Setup-windows-x64.exe`).
- Windows 10 (1809 or newer) or Windows 11, 64-bit.
- Airglow is unsigned, so SmartScreen may warn; verify checksums against `SHA256SUMS.txt` or attestations via `gh attestation verify <file> --owner Heavenlystorm`.

## Downloads

- `Airglow-Setup-windows-x64.exe` (also published as `Airglow-Setup-3.1.1-windows-x64.exe`): recommended full installer with Airglow, LibreHardwareMonitor 0.9.6, PawnIO 2.2.0, OpenRGB 1.1 and the Visual C++ runtime installer.
- `Airglow.exe`: standalone portable executable.
- `Airglow-Helper-windows-x64.zip`: helper pack used by portable Airglow's in-app setup, and for manual or offline setup.
- `Airglow-3.1.1-windows-x64-portable.zip`: portable archive with `Airglow.exe`, `airglow.ico`, `README.md`, `LICENSE`, the full install guide, the third-party notices and `licenses/`.
- `SHA256SUMS.txt`: SHA-256 checksums.

---

[airglowrgb.com](https://airglowrgb.com/) · [Download and install guide](https://airglowrgb.com/download/) · [Full install guide](https://github.com/Heavenlystorm/airglow/blob/v3.1.1/docs/FULL_INSTALL.md) · [Third-party notices](https://github.com/Heavenlystorm/airglow/blob/v3.1.1/THIRD_PARTY_NOTICES.md) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
