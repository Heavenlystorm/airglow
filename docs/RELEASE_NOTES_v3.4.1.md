Airglow 3.4.1 for Windows 10 and 11 (x64)

[**Download the full Windows installer**](https://github.com/Heavenlystorm/airglow/releases/download/v3.4.1/Airglow-Setup-3.4.1-windows-x64.exe)

## NZXT Control Hub startup

Opening Airglow could briefly run the fans at full speed on the five-port NZXT Control Hub (`1e71:2022`). Airglow now checks the hub’s live reports first. If they confirm that the fans are already configured, Airglow skips detection. If the reports are missing or unclear, it runs detection once.

When the first live temperature arrives in time, Airglow can start directly on your saved fan curve. High temperatures or missing sensor readings can still raise fan speeds for safety. The fans may also spin up during a cold start, after reconnecting USB or when waking the PC.

## Updating

For a normal per-user installation, open **Settings → Updates**, select **Stable** and choose **Check for updates**. This fix needs only the app update. Keep your existing curves and hardware tools.

For a new installation, a protected app folder or an app running as administrator, quit Airglow from the tray if it’s open and run the full installer. The installer includes the hardware tools and runtime.

This release is unsigned. [Windows checksums](https://github.com/Heavenlystorm/airglow/releases/download/v3.4.1/SHA256SUMS.txt) · [Windows installation guide](https://github.com/Heavenlystorm/airglow/blob/v3.4.1/docs/FULL_INSTALL.md) · [Linux installers](https://github.com/Heavenlystorm/airglow/releases/tag/linux-v3.4.1)
