Airglow 3.4.0 beta 2 for Windows 10 and 11 (x64)

**This update fixes repeated fan speed surges on NZXT USB controllers.** If your fans keep speeding up and slowing down on Windows beta 1 while temperatures stay steady, update to beta 2. You can keep your current fan curves.

[**Download the full Windows installer**](https://github.com/Heavenlystorm/airglow/releases/download/v3.4.0-beta.2/Airglow-Setup-3.4.0-beta.2-windows-x64.exe)

## How to update

- **Already using Airglow on Windows?** In **Settings → Updates**, choose **Beta**, then **Check for updates**. Select **Download Windows update** and **Restart to update**. This updates the app and keeps your hardware tools in place.
- **Installing for the first time?** Open the full installer and leave hardware setup selected. The app, hardware tools, driver and runtime are included. If setup asks you to restart Windows, reopen Airglow and choose **Finish setup**.

## What changed

Windows can pad a 64-byte fan command to the controller’s full report size. On the NZXT Control Hub, that size is 512 bytes. Beta 1 counted a successful padded write as a failure. After two apparent failures, Airglow could reconnect to the controller about every ten seconds and restart fan detection.

Beta 2 accepts complete padded writes during normal operation and when handing off fan control. Short writes and USB errors still trigger recovery. Temperature limits, fan curves and startup protections are unchanged.

This Windows beta is unsigned. The [checksums](https://github.com/Heavenlystorm/airglow/releases/download/v3.4.0-beta.2/SHA256SUMS.txt) and GitHub build attestations cover the Windows downloads. [Windows Stable](https://github.com/Heavenlystorm/airglow/releases/latest) and [Linux beta 1](https://github.com/Heavenlystorm/airglow/releases/tag/linux-v3.4.0-beta.1) are unchanged.

[Windows installation guide](https://github.com/Heavenlystorm/airglow/blob/v3.4.0-beta.2/docs/FULL_INSTALL.md) · [Other features in 3.4.0](https://github.com/Heavenlystorm/airglow/blob/v3.4.0-beta.2/docs/RELEASE_NOTES_v3.4.0-beta.1.md#whats-new)
