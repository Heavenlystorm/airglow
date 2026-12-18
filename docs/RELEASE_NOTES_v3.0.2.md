# Airglow 3.0.2

3.0.2 fixes the visible-window DirectX 12 memory leak reported in [#21](https://github.com/Heavenlystorm/airglow/issues/21) along with reliability fixes across hardware control, UI interactions and the setup helper.

## DX12 adapter selection & visible-window memory leak (#21)

Previously, Airglow unconditionally defaulted `WGPU_POWER_PREF=low` on Windows so hybrid laptops would stay on their integrated GPU. On desktop PCs where a discrete GPU (such as an RTX 3080) drives the display while an unused Intel iGPU is still enabled, `wgpu` ranked the integrated GPU ahead of the discrete GPU even though it had no monitors attached. That forced D3D12 rendering onto the unused iGPU with continuous cross-adapter DWM composition, causing private memory to climb whenever the main window was visible and active.

- Airglow now probes DXGI's primary display adapter at startup (`EnumAdapters1(0)`). When the primary adapter is hardware with an attached output, it defaults `WGPU_POWER_PREF=none`, preserving Windows/DXGI display ownership (discrete GPU on multi-GPU desktops, integrated GPU on hybrid laptops, and per-app overrides in Windows Settings → System → Display → Graphics). Otherwise it defaults to `high`.
- User-set `WGPU_POWER_PREF` and `WGPU_BACKEND` environment variables continue to take precedence.

## Hardware, fan control & core stability

- **HID fan control & Auto-Tune safety:** Single transient HID fan-write errors no longer disable the controller immediately or zero out hub RPMs (preventing false Auto-Tune stall aborts); Airglow now tolerates one transient write error before faulting, retries cleanly on failure, and monitors hub errors even on fan-only hubs or when LEDs are paused.
- **LibreHardwareMonitor recovery & failsafe floor:** Transport failures no longer lock out fan-curve updates for 15 seconds after LHM reconnects or erase previously sent duties above the failsafe floor, and chunked HTTP responses retry `EINTR`, drain trailers, and cleanly retry stale keep-alive sockets on mid-body closes.
- **OpenRGB multi-zone routing & framing:** Removing or resizing earlier zones on a multi-zone controller now sends per-zone `UpdateZoneLEDs` packets instead of shifting remaining zones onto wrong physical LEDs, and `disconnect()` / stream liveness checks handle partial headers and corrupt streams cleanly.
- **Config, updater, audio & IPC reliability:**
  - Unreadable `config.json` files that cannot be backed up stay protected from overwrite on subsequent UI edits.
  - The self-updater keeps `Airglow.exe.bak` until `Start-Process` succeeds and rolls back and relaunches the previous binary if launching the updated binary fails.
  - WASAPI loopback audio capture activates a fresh `IAudioClient` and switches to polling mode when `EVENTCALLBACK` initialization fails.
  - Enabling/disabling Windows autostart handles profiles where `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` does not exist yet.
  - Local IPC clients holding idle HTTP/1.1 `keep-alive` connections no longer starve queued requests across the 4-worker pool.

## UI & setup helper

- **Window modes & Bento Grid:** Closing to tray resets `is_fullscreen`; entering compact mode exits fullscreen cleanly, and leaving compact mode via Fullscreen or Theater restores window size, scale and decorations. Dragged Bento Grid tiles and entrance veils stay clipped inside the scroll viewport, and active drags cancel on window focus loss or `Escape`.
- **Stage & fan curve editors:** Narrow Overview stage tiles no longer panic on hover tooltip width clamping; stage arrange-drag handles edges, release redraws, focus loss and non-animated cache keys/badges accurately. Fan curve plots now hold flat up to `90 °C` before stepping to `100 %` (matching hardware fan curves), support Fahrenheit labels across Overview mini-curves and compact safety badges, and avoid curve-drag edge stalls and `>100 °C` clamp overflows.
- **Lighting, updates & setup helper:** Narrow windows stack Lighting controls cleanly without overflowing, the active zone pill remains visible past `max_zone_pills`, and the update button cannot be clicked while an update download is in progress. In `AirglowSetup`, competing autostarts are disabled only after install verification passes (with rollback of newly registered tasks/manifest on failure), elevated `vc_redist.x64.exe /log` logs through admin staging before safe copy, partial `--components` runs preserve untouched on-disk backends, and autostart command parsing no longer splits on `.exe` inside directory names.

## Upgrading from 3.0.1

- Update from inside the app under **Settings → Updates and about**, or run the 3.0.2 installer (`Airglow-Setup-windows-x64.exe`).
- Windows 10 (1809 or newer) or Windows 11, 64-bit.
- Airglow is unsigned, so SmartScreen may warn; verify checksums against `SHA256SUMS.txt` or attestations via `gh attestation verify <file> --owner Heavenlystorm`.

## Downloads

- `Airglow-Setup-windows-x64.exe` (also published as `Airglow-Setup-3.0.2-windows-x64.exe`): recommended full installer with Airglow, LibreHardwareMonitor 0.9.6, PawnIO 2.2.0, OpenRGB 1.1 and the Visual C++ runtime installer.
- `Airglow.exe`: standalone portable executable.
- `Airglow-Helper-windows-x64.zip`: helper pack used by portable Airglow's in-app setup, and for manual or offline setup.
- `Airglow-3.0.2-windows-x64-portable.zip`: portable archive with `Airglow.exe`, `airglow.ico`, `README.md`, `LICENSE`, the full install guide, the third-party notices and `licenses/`.
- `SHA256SUMS.txt`: SHA-256 checksums.

---

[airglowrgb.com](https://airglowrgb.com/) · [Download and install guide](https://airglowrgb.com/download/) · [Full install guide](https://github.com/Heavenlystorm/airglow/blob/v3.0.2/docs/FULL_INSTALL.md) · [Third-party notices](https://github.com/Heavenlystorm/airglow/blob/v3.0.2/THIRD_PARTY_NOTICES.md) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
