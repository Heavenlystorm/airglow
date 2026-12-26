Airglow 3.4.0 beta 1 for Windows 10 and 11 (x64)

[**Download the full Windows installer**](https://github.com/Heavenlystorm/airglow/releases/download/v3.4.0-beta.1/Airglow-Setup-3.4.0-beta.1-windows-x64.exe)

Quit Airglow, open the installer and leave hardware setup selected. The app, hardware tools, driver and runtime are included. If setup asks you to restart, open Airglow afterward and choose **Finish setup**. You can try **Airglow Preview** with a sample PC and hardware output off.

Already on Windows? The default Stable channel stays on the current stable Windows release. The Beta channel updates the app alone. Run the full installer once to refresh older hardware tools. The other files below support portable installations and existing updaters.

## What's new

- **Arrange your PC and desk.** Choose from 17 layouts, including dual-chamber, inverted, small-form-factor, horizontal, rackmount, open bench, laptop and handheld designs. Move and rotate zones or fine-tune their position with the arrow keys. Cancel restores the arrangement without changing wiring or LED counts.
- **Reconnect controllers.** Airglow keeps channel assignments across device reordering and distinguishes matching controllers when they expose stable identifiers. Sparse keyboards and multi-zone devices have improved mapping.
- **Keep an existing OpenRGB service.** Setup verifies the SDK endpoint and keeps other OpenRGB startup settings. The included service has its own profile.
- **Check cooling feedback.** Airglow waits for live readings after startup and wake. It expires stale USB readings and cancels fan tuning when an enrolled channel loses RPM feedback.
- **Troubleshoot locally.** Settings → Backup and diagnostics can export device and sensor counts without serials, custom names or system paths. Review the report before sharing.

This beta is unsigned. Check the [Windows checksums](https://github.com/Heavenlystorm/airglow/releases/download/v3.4.0-beta.1/SHA256SUMS.txt) before installing. Hardware coverage varies. Keep firmware cooling enabled and verify sensor readings before changing a fan curve.

[Windows installation guide](https://github.com/Heavenlystorm/airglow/blob/v3.4.0-beta.1/docs/FULL_INSTALL.md) · [Stable Windows release](https://github.com/Heavenlystorm/airglow/releases/latest) · [Linux beta](https://github.com/Heavenlystorm/airglow/releases/tag/linux-v3.4.0-beta.1)
