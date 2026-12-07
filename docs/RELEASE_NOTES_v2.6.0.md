# Airglow 2.6.0 — Journeys, Localhost IPC & Reliability

Airglow 2.6.0 introduces four multi-minute **Lighting Journeys**, an authenticated loopback **HTTP IPC server** for local integrations, a lower-allocation engine and sensor pipeline, and a thorough reliability, safety and UI polish pass on top of [2.5.1](https://github.com/Heavenlystorm/airglow/releases/tag/v2.5.1).

## Lighting Journeys

- **Four 5-act choreographed symphonies.** *Celestial Odyssey* (`3:30`), *Abyssal Reef* (`3:20`), *Tempest Nocturne* (`3:40`) and *Solar Genesis* (`3:30`) evolve smoothly across 2D rig coordinates and individual fan rings, looping seamlessly with zero wrap discontinuity.
- **Interactive act scrubber & speed control.** Jump directly to Acts I–V from the Lighting inspector, reset to the opening act, tune direction and hue shift, or scale total runtime from `0.35×` to `2.5×`.
- **Per-zone journey timing.** Zones running their own journey override track elapsed time, speed and act seeking independently of the whole-rig scene.

## Localhost HTTP IPC API

- **Loopback integration server (`127.0.0.1:17421`).** External tools and Stream Deck profiles can query status (`GET /status`) and switch profiles, ephemeral ambient palettes, or modes (`POST /preset`, `POST /palette`, `POST /mode`) through the single-writer engine loop.
- **Hardened by default.** Strictly binds to loopback, validates a loopback `Host` header, rejects any browser `Origin` header, requires `Content-Type: application/json` on `POST`, and enforces constant-time `Authorization: Bearer <token>` authentication using a per-install 32-byte random token stored at `%APPDATA%\Airglow-rs\ipc.token`.
- **Easy to turn off.** Toggle the IPC server live in **Settings → Sensors and devices** (`ipc_enabled`), or disable both hardware output and IPC for headless/preview runs with `AIRGLOW_NO_HARDWARE=1`.

## Performance & Efficiency

- **Quiet behind games.** UI animations, live accent ticks, and 30 FPS preview snapshots now actually pause while the window is unfocused or minimised (while physical RGB hardware continues animating independently on the engine thread).
- **Zero-polling background wakeups.** System tray clicks, tray menu selections, global hotkeys and single-instance show events are now fully event-driven instead of waking a 100 ms timer indefinitely.
- **Lower-allocation hot paths.** Added a persistent HTTP/1.1 keep-alive client and zero-DOM borrowed JSON parser for LibreHardwareMonitor, stack-allocated USB HID streaming, reusable OpenRGB packet buffers, 3-slot pooled engine frames with cached effective scene evaluation, in-place effect rendering, cached halo sparklines, batched stage dot-matrix paths, cached stage labels, and cached Iced theme tokens.
- **Command-rate capping & adaptive rescans.** Rapid brightness slider drags stay bounded to the 30 FPS engine cadence, and rigs without USB HID controllers no longer trigger 10-second hardware rescans forever.

## Reliability, Safety & Polish

- **Config & crash protection.** Corrupt `config.json` files are backed up to `config.json.corrupt-<timestamp>` with a visible warning banner and autosave suppression until you make an explicit change. Atomic config, cooling and backup writes now flush via `sync_all()` before rename, and release builds install a panic hook writing crash traces to `%APPDATA%\Airglow-rs\airglow-crash.log`.
- **End-to-end 20% fan safety floor.** Enforced the `20%` anti-stall minimum duty across curve math, failsafe, NZXT HID packets, LHM fan writes, config normalisation and rig bundle imports. `LhmFanController` also enters failsafe on abnormal drop, LHM chunked decoding guards against integer overflow, and cooling sessions checkpoint periodically so crashes keep recorded samples.
- **Mandatory update verification & hardware recovery.** The in-app updater now refuses to stage releases without a valid `SHA256SUMS.txt` checksum, OpenRGB disconnects cleanly when a handshake yields zero controllers so rescans recover, and per-channel HID write errors no longer drop healthy sibling channels.
- **UI & workflow fixes.** Coalesced continuous Studio slider/colour-wheel drags into single undo steps; scoped `Ctrl+Z` / `Ctrl+Y` to Studio and guarded shortcuts while typing; persisted real maximised window state and preserved restore size on `Ctrl+M`; fixed hover probes on Power, Fan Curve and Stage canvases; clamped colour-wheel back-ease bounce inside the bezel; drained multi-action tray/hotkey queues without drops; surfaced dead-engine errors instead of silent toasts; preserved existing settings on partial Airglow 1.x imports; clamped zone LED counts safely; made `00:00 → 00:00` time windows match all day; switched long-uptime clocks to `f64` with clamped `dt`; and enabled `cargo clippy --all-targets -- -D warnings` in CI and release workflows.

## Downloads

- **`Airglow.exe`** — Standalone portable Windows x64 executable.
- **`Airglow-2.6.0-windows-x64-portable.zip`** — Portable archive with `Airglow.exe`, `airglow.ico`, `README.md` and `LICENSE`.
- **`SHA256SUMS.txt`** — SHA-256 checksums.

---

**Website & guides:** [airglowrgb.com](https://airglowrgb.com/) · [Download & install guide](https://airglowrgb.com/download/) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
