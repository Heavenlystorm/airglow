# Airglow 2.9.0

2.9.0 has no new features. Airglow now uses about half the memory when it sits in the tray, and every effect looks exactly as it did in [2.8.0](https://github.com/Heavenlystorm/airglow/releases/tag/v2.8.0).

## Lighter in the tray

Measured on my PC in tray mode (`--background`) with hardware output turned off, 30 seconds after start:

| | 2.8.0 | 2.9.0 |
| --- | --- | --- |
| Memory (working set) | 41.9 MiB | 21.1 MiB |
| Private memory | 9.0 MiB | 4.6 MiB |
| Windows handles | 523 | 229 |
| CPU time over 10 s | 94 ms | 0 ms |
| Airglow.exe size | 26.1 MB | 23.0 MB |

What changed under the hood:

- CPU and memory use are read straight from Windows, and running processes are listed with a lighter Windows call.
- Settings are saved on a background thread. If a save fails it is retried, and anything unsaved is written on exit.
- Screen ambience keeps one capture buffer instead of creating a new one every frame.
- OpenRGB colours go out in one write per frame.
- The update check skips downloading the release list when GitHub says nothing changed, and checking a new version's SHA-256 no longer starts PowerShell.

## Fixes

- Eco mode keeps every tab at 15 FPS. Before, tabs without animation still redrew at 30 FPS whenever new sensor or lighting data came in.

## Downloads

- **`Airglow.exe`**: standalone portable Windows x64 executable.
- **`Airglow-2.9.0-windows-x64-portable.zip`**: portable archive with `Airglow.exe`, `airglow.ico`, `README.md` and `LICENSE`.
- **`SHA256SUMS.txt`**: SHA-256 checksums.

---

**Website & guides:** [airglowrgb.com](https://airglowrgb.com/) · [Download & install guide](https://airglowrgb.com/download/) · [Supported hardware](https://airglowrgb.com/supported-hardware/) · [Fan control](https://airglowrgb.com/fan-control/)
