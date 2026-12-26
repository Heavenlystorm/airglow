Airglow 3.4.0 for Linux (x86-64)

Download one package for your desktop. If you have the Linux beta, quit Airglow and open the new package of the same type.

| Desktop | Full installer |
| --- | --- |
| Ubuntu 22.04 and Debian 12 | [**Download .deb**](https://github.com/Heavenlystorm/airglow/releases/download/linux-v3.4.0/Airglow-Setup-3.4.0-linux-x86_64.deb) |
| Fedora 44 | [**Download .rpm**](https://github.com/Heavenlystorm/airglow/releases/download/linux-v3.4.0/Airglow-Setup-3.4.0-linux-x86_64.rpm) |

Open the file with your desktop software installer, choose **Install** or **Update** and approve the system prompt. The app, runtime libraries, OpenRGB bridge and USB access rules are included. Installation works offline. The sources archive is for maintainers.

## Getting started

- Open **Airglow Preview** to explore a sample PC without accessing hardware. Open **Airglow** to connect controllers. Use **Lighting → Arrange** to move and rotate zones across 17 layouts.
- Airglow can use your existing OpenRGB SDK server. If the included bridge fails to start, check for a port conflict and choose **Rescan**. USB access rules cover specific products. Some motherboard, GPU and memory lighting requires access that Airglow leaves disabled.
- In **Settings → Updates**, choose **Stable** for normal updates. Linux offers the same package type you installed. Windows releases stay separate.

## Cooling and desktop support

- Airglow tracks temperatures across CPU sockets and GPUs. A cooler device cannot hide a missing reading from a previously active sensor. A returning fan speed alone cannot lower the temperature fallback. Recovery on one USB hub leaves responsive hubs running.
- Hardware readings labeled as thermal limits, margins or headroom are excluded from fan curves and emergency cooling decisions.
- Linux motherboard RPM readings are read-only. Supported USB hubs can use manual curves. Auto-Tune is unavailable with native Linux sensors. Keep a working firmware cooling profile and check the readings on your own PC.
- The dashboard supports X11 and Wayland. Screen ambience and desktop idle detection require X11. Audio ambience needs a compatible playback monitor. Without a tray host, Airglow opens a window.

These unsigned packages target x86-64 desktops with glibc 2.35 or later. Package tests use virtual displays and simulated controllers. Check the [Linux checksums](https://github.com/Heavenlystorm/airglow/releases/download/linux-v3.4.0/SHA256SUMS) and GitHub build attestations before installing.

[Linux installation guide](https://github.com/Heavenlystorm/airglow/blob/linux-v3.4.0/docs/LINUX.md) · [Windows installer](https://github.com/Heavenlystorm/airglow/releases/tag/v3.4.0)
