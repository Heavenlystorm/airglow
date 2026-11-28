# Airglow 2.3.0 — GPU, CPU & Memory Efficiency Overhaul + Refined Visual Craft

Airglow 2.3.0 slashes idle and active GPU, CPU, thread, and RAM usage across both the Rust engine (`airglow-core`) and the Iced DX12 interface (`airglow-ui`), while sharpening visual craft across all 13 design themes.

## Live Benchmark (v2.2.3 vs v2.3.0, Windows x64, 60 FPS cap)

| Mode | Metric | v2.2.3 | v2.3.0 | Change |
|---|---|---:|---:|---:|
| **Overview** *(canvas anim Off, fans On)* | GPU Utilization | `2.09%` | `0.10%` | **-95%** |
| | 1-Core CPU | `6.68%` | `3.65%` | **-45%** |
| | Working Set / Threads | `211.5 MB` / `62` | `148.5 MB` / `36` | **-30% RAM / -42% threads** |
| **Devices** *(static tab idle)* | GPU Utilization | `2.10%` | `0.03%` | **-99%** |
| | 1-Core CPU | `7.45%` | `2.11%` | **-72%** |
| | Working Set / Threads | `211.8 MB` / `63` | `148.4 MB` / `38` | **-30% RAM / -40% threads** |
| **Theater** *(60 FPS live rig)* | GPU Utilization | `9.84%` | `7.51%` | **-24%** |
| | 1-Core CPU | `29.60%` | `21.41%` | **-28%** |
| | Working Set / Priv / Threads | `214.1` / `336.6 MB` / `64` | `138.3` / `274.4 MB` / `36` | **-35% WS / -44% threads** |
| **Tray Background** (`--background`) | Resources | — | `23.2 MB WS` / `9.1 MB Priv` / `11` threads / `1.94%` CPU / `0.00%` GPU | Zero GPU DLLs |

## Key Improvements in 2.3.0
- **DirectX 12 Backend & Compact Async Runtime**:
  - Defaults `WGPU_BACKEND=dx12` on Windows before GPU initialization, eliminating unnecessary Vulkan/OpenGL (`vulkan-1.dll`, `nvoglv64.dll`) driver loading.
  - Replaced the oversized default Tokio pool with `CompactTokioExecutor` (`worker_threads(2)`, `max_blocking_threads(4)`) and trimmed `tokio` workspace features.
- **Bayer-Dithered Backdrop Texture & Cached Bokeh Motes**:
  - Replaced the 62-circle / 6,400-dot `WindowBackdropCanvas` with a cached `320×180` linear-light analytical gradient + 4×4 ordered Bayer-dithered `image::Handle` (`build_backdrop_handle`) tailored per all 13 `DesignId`s.
  - Replaced heavy per-frame particles with `BackdropMotesCanvas` using dual `canvas::Cache` layers (`grid_cache` + `motes_cache`) so static/paused views do zero per-frame mote tessellation, and lazy-loaded Firefly PNG artworks only when Firefly/Theater/Compact mode is active.
- **Event-Driven UI Subscriptions & Single-Pass Frame Scheduling**:
  - Replaced unconditional 60 FPS polling with `EngineWatchSub` (`EngineHandle::subscribe()`), a lightweight 100ms `BackgroundPollSub` (waking the UI only on pending tray/hotkey/single-instance events), and conditional `AnimTick` / 1s `HousekeepingTick`.
  - Synchronized `EngineCommand::SetUiLivePreview(bool)` so hardware RGB stays at full 30 FPS while unchanged-state UI broadcasts are suppressed on static tabs.
  - Synchronized `engine.rx` directly inside `AnimTick` at `<= 33ms` to eliminate redundant extra redraws on 30/60 FPS animated screens, and dropped `anim_ms` to `None` (0 FPS idle) on static configuration tabs (`Devices`, `Automations`, `Settings` non-Appearance).
- **Zero-Copy `airglow-core` Snapshots & Leaner Polling**:
  - Shared `ZoneFrame.{canvas_pos, fan_rings}` via `Arc` from `ZoneGeometry` and `Arc`-wrapped `EngineSnapshot` fields (`config`, `sensors`, history vectors, `lhm_channels`, `conflicts`, `activity_log`, `cooling_sessions`, `hid_devices`) rebuilt only on change.
  - Reused `SensorPoller`'s persistent `sysinfo::System` and LHM HTTP read buffer, queried `exe()` paths only for `path_must_have` (`gcc.exe`) matches, and skipped process enumeration when no `AppRunning` automation rule is enabled (except the 6s conflict guard).
- **Widget Caching, Refined Shadows & Sharper Stage Lighting**:
  - Added `canvas::Cache` layers across `BrandMarkCanvas`, `HeaderGlowCanvas`, `EffectThumbCanvas` (cached static showcase frames in Overview Profiles & Harmony strips), `PowerGraphCanvas`, and `MiniFanCurveCanvas`.
  - Refined volumetric LED halos (2 calibrated bloom layers + bright specular core) and elevated the cached `animate_lighting == false` rig board with dormant dark LED sockets and anodized inner glass highlights.
  - Tightened card shadow `blur_radius` across all 13 designs from `18.0..26.0` to crisp `12.0..16.0` with refined border contrast, and quantized tray tint updates (`/ 16`).

## Downloads
- **`Airglow.exe`** — Standalone portable Windows x64 executable (double-click to run).
- **`Airglow-2.3.0-windows-x64-portable.zip`** — Portable archive with `Airglow.exe`, `airglow.ico`, `README.md`, and `LICENSE`.
- **`SHA256SUMS.txt`** — SHA-256 verification checksums.
