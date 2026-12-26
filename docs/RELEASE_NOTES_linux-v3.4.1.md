Airglow 3.4.1 for Linux (x86-64)

| Desktop | Full installer |
| --- | --- |
| Ubuntu 22.04 and Debian 12 | [**Download .deb**](https://github.com/Heavenlystorm/airglow/releases/download/linux-v3.4.1/Airglow-Setup-3.4.1-linux-x86_64.deb) |
| Fedora 44 | [**Download .rpm**](https://github.com/Heavenlystorm/airglow/releases/download/linux-v3.4.1/Airglow-Setup-3.4.1-linux-x86_64.rpm) |

## NZXT Control Hub startup

Opening Airglow could briefly run the fans at full speed on the five-port NZXT Control Hub (`1e71:2022`). Airglow now reuses the hub’s live reports when they confirm the fans are already configured. If the reports are missing or unclear, it runs detection once.

With a timely first temperature reading, Airglow can start directly on your saved USB fan curve. High temperatures and missing readings can still trigger faster cooling. Fans may also spin up during a cold start, after reconnecting USB or when waking the PC. Motherboard fan speeds remain read-only on Linux.

## Updating

Choose **Stable** in **Settings → Updates** to check for a matching Linux package. Quit Airglow and open the same package type you installed before. Your saved curves stay in place. Each package includes the runtime libraries, OpenRGB bridge and USB access rules.

These packages are unsigned. [Linux checksums](https://github.com/Heavenlystorm/airglow/releases/download/linux-v3.4.1/SHA256SUMS) · [Linux installation guide](https://github.com/Heavenlystorm/airglow/blob/linux-v3.4.1/docs/LINUX.md) · [Linux sources](https://github.com/Heavenlystorm/airglow/releases/download/linux-v3.4.1/Airglow-3.4.1-linux-sources.tar.gz) · [Windows installer](https://github.com/Heavenlystorm/airglow/releases/tag/v3.4.1)
