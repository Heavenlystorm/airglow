# Airglow 3.0.3

3.0.3 is a hardening and reliability release across `airglow-core`, `airglow-setup` and `airglow-ui`. It fixes a UTF-8 crash in the Command Palette, strengthens NZXT fan failsafe handover and Auto-Tune control, hardens updater and `AirglowSetup` rollback and filesystem security, and polishes narrow-window UI responsiveness and Fahrenheit formatting.

## Security & setup hardening

- **Updater & helper-pack integrity (`airglow-core`):** Re-verifies the staged binary's SHA-256 checksum before launching an update, caps `SHA256SUMS.txt` reads, launches and relaunches executables via `ProcessStartInfo` so paths containing `[` or `]` work safely, guards rollback behind `$backedUp` and `try/catch` before cleanup, creates updater scripts with `create_new`, and writes downloaded helper packs through unique `.part` temp files with `sync_all`, retry renames, and atomic `.sha256` writes. Properly accepts `3010` (`reboot_required`) setup results while rejecting non-`NotFound` errors when clearing stale result files.
- **DLL search-order & reparse/path hardening (`airglow-setup` & `airglow-ui`):** Links `/DEPENDENTLOADFLAG:0x800` on `airglow-setup.exe` and calls `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)`; loads `shcore.dll` and `dxgi.dll` with `LOAD_LIBRARY_SEARCH_SYSTEM32` in `airglow-ui`. Rejects hard-linked files (`nNumberOfLinks > 1`), blocks `\\.\`, `\\?\GLOBALROOT\`, `\\?\Volume{`, and `\\?\UNC\` prefixes, resolves deepest existing ancestors via `GetFinalPathNameByHandleW` (catching 8.3 short paths) before directory creation or log rotation, disposes failed `create_new` temp files cleanly (`GENERIC_WRITE | DELETE` + `FileDispositionInfo`), caps Startup `.lnk` reads at 256 KiB without following symlinks, re-verifies full process paths inside `terminate_pid`, and writes `vcredist.log` copies via `write_atomic_no_reparse`.
- **Transactional rollback & localized task checks (`airglow-setup` & CI):** Preserves backed-up/fresh backend directories and task XML snapshots (handling UTF-8 BOMs and restarting Step 1-stopped tasks on early failures) inside `InstallRollbackGuard` until commit, removes destructive directory-swap fallbacks, persists disabled autostarts incrementally, decodes localized `schtasks.exe` output via `GetOEMCP()`, uses `TaskQueryState::{Present, Missing, Unknown}` so clean uninstalls skip unnecessary UAC prompts without hiding query errors, checks indirect admin groups (`LG_INCLUDE_INDIRECT`), ignores tombstoned `PawnIO` registry entries (`DeleteFlag == 1`), verifies `vcredist.log` in smoke tests, and fixes smoke-log upload exclusion globs in release CI.

## Hardware, fan control & core stability

- **NZXT failsafe handover & `95 °C` thermal safety:** Tracks `last_ack_duty` separately from retry clears, always runs NZXT shutdown/panic handover when `has_fan_ports()` is true using the maximum of live/requested/acknowledged duty and the failsafe floor with up to 3 write retries, and unifies core/hysteresis thermal safety onto `95.0 °C` with `.is_finite()` (`NaN`) guards.
- **LibreHardwareMonitor & OpenRGB stability:** Continues releasing remaining LHM channels within a 3 s deadline on `StreamClosed` while preserving unreleased channels for `Drop` failsafe, stops treating `Rejected` never-driven channels as active, bypasses per-tick send throttling during Fan Auto-Tune, and fixes thousands-separator RPM parsing. Enforces 100 ms / 4 KiB deadlines and initial nonblocking reads in OpenRGB stream liveness checks, handles packet `100` (`DeviceListUpdated`), caps concurrent probe threads at 1, and runs 5 s keepalives even during active write routes.
- **Config, migration, audio, IPC & effects:** Switches the unread-config overwrite guard to `try_exists()` with unique temp saves and retry renames; normalizes imported presets and avoids false `fan_curve: None` migration warnings; skips symlinks/junctions and caps `.html` reads at 2 MiB during Airglow 1.x migration; prevents duplicate OpenRGB controllers in geometry migration; releases `IAudioClient` before `CloseHandle` and scopes WASAPI polling fallback per endpoint; enforces total localhost IPC read deadlines, zero-timeout expiry checks, and validated `100 Continue` responses; and fixes `MeteorShower` centering and `TempestNocturne` Act III rain wrapping.

## Interface & usability

- **Command Palette crash fix & responsive views (`airglow-ui`):** Fixes a UTF-8 byte-indexing panic (`+ 1` instead of `char::len_utf8`) when matching non-ASCII queries in the Command Palette, clamps Command Palette and Profile menus to the window size, exposes `"tuned"` fan curves dynamically in pickers, and wraps headers, grids, customizer controls, and `AutoActionDraft::FanCurve` buttons cleanly down to `390×370`.
- **Canvas, curves & platform fixes (`airglow-ui`):** Adds `Escape` and focus-loss recovery for Bento Grid and Color Wheel drags; keeps fixed `20..=75` / `40..=100` Cool/Hot thermal slider ranges with cross-clamping; renders narrow curve/hot-band headers and `95 °C` safety cliffs cleanly; wraps negative zone angles consistently (`rem_euclid(360.0)`); replaces `GlideTracker` pointer sampling with `to_bits()` slice comparisons; invalidates static Overview stage caches across `°F`, lighting-toggle, and swatch updates; filters remote and Microsoft Basic Display DXGI adapters (`0x1414`), clears fullscreen on `--compact --fullscreen`, and resolves restore size from the active monitor.

## Upgrading from 3.0.2

- Update from inside the app under **Settings → Updates and about**, or run the 3.0.3 installer (`Airglow-Setup-windows-x64.exe`).
- Windows 10 (1809 or newer) or Windows 11, 64-bit.
- Airglow is unsigned, so SmartScreen may warn; verify checksums against `SHA256SUMS.txt` or attestations via `gh attestation verify <file> --owner Heavenlystorm`.

## Downloads

- `Airglow-Setup-windows-x64.exe` (also published as `Airglow-Setup-3.0.3-windows-x64.exe`): recommended full installer with Airglow, LibreHardwareMonitor 0.9.6, PawnIO 2.2.0, OpenRGB 1.1 and the Visual C++ runtime installer.
- `Airglow.exe`: standalone portable executable.
- `Airglow-Helper-windows-x64.zip`: helper pack used by portable Airglow's in-app setup, and for manual or offline setup.
- `Airglow-3.0.3-windows-x64-portable.zip`: portable archive with `Airglow.exe`, `airglow.ico`, `README.md`, `LICENSE`, the full install guide, the third-party notices and `licenses/`.
- `SHA256SUMS.txt`: SHA-256 checksums.

---

[airglowrgb.com](https://airglowrgb.com/) · [Download and install guide](https://airglowrgb.com/download/) · [Full install guide](https://github.com/Heavenlystorm/airglow/blob/v3.0.3/docs/FULL_INSTALL.md) · [Third-party notices](https://github.com/Heavenlystorm/airglow/blob/v3.0.3/THIRD_PARTY_NOTICES.md) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
