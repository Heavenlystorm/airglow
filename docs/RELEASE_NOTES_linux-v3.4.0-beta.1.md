Airglow 3.4.0 beta 1 for Linux (x86-64)

Download one installer for your desktop.

| System | Full installer |
| --- | --- |
| Ubuntu 22.04 and Debian 12 | [**Download .deb**](https://github.com/Heavenlystorm/airglow/releases/download/linux-v3.4.0-beta.1/Airglow-Setup-3.4.0-beta.1-linux-x86_64.deb) |
| Fedora 44 | [**Download .rpm**](https://github.com/Heavenlystorm/airglow/releases/download/linux-v3.4.0-beta.1/Airglow-Setup-3.4.0-beta.1-linux-x86_64.rpm) |

Open the file in your desktop software installer, click **Install** and approve the system prompt. The app, runtime libraries, OpenRGB bridge and USB access rules are included. No terminal commands or separate dependencies are needed. The sources archive is for maintainers.

Launch **Airglow Preview** to explore 17 layouts with a sample PC. Launch **Airglow** to connect your hardware. Choose **Lighting → Arrange** to move and rotate zones. If you already run an OpenRGB SDK service, Airglow can use it and will leave it running when you exit.

## What to expect

- The dashboard supports X11 and Wayland. Screen ambience and desktop idle detection require X11 in this build. Audio ambience needs a compatible playback monitor. Without a tray host, Airglow opens a window.
- Temperatures and fan speeds come from Linux sensors. Motherboard RPM is read-only. Supported USB hubs can use manual curves. Fan auto-tuning is unavailable on Linux.
- Access rules cover specific USB products. Some motherboard, GPU and memory lighting needs access that this beta leaves disabled.
- Updates stay on Linux and match the installed package format. Quit Airglow and open the newer package in the desktop installer.

These unsigned packages target x86-64 desktops with glibc 2.35 or newer. Check the [Linux checksums](https://github.com/Heavenlystorm/airglow/releases/download/linux-v3.4.0-beta.1/SHA256SUMS) before installing. Automated tests use virtual displays and simulated controllers. Keep firmware cooling enabled and verify readings on your PC before changing fan curves.

[Linux installation guide](https://github.com/Heavenlystorm/airglow/blob/linux-v3.4.0-beta.1/docs/LINUX.md) · [Windows beta](https://github.com/Heavenlystorm/airglow/releases/tag/v3.4.0-beta.1)
