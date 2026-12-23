# Airglow 3.2.1

This update fixes an Overview layout issue when Airglow starts maximized with **Auto** interface scaling. On a 2560 × 1440 display, the last row could open below the bottom of the window until you restored and maximized it again. Airglow now uses the current window dimensions to fit the tiles on the first launch.

![Airglow’s Aurora Overview with lighting, profile previews and sensor charts](https://raw.githubusercontent.com/Heavenlystorm/airglow/v3.2.1/docs/screenshots/overview.png)

*The screenshot shows the 3.2 Aurora design with a sample rig and simulated readings.*

## The Aurora redesign

- The ribbon above the workspace follows the colours of your lights. The rig preview shows continuous LED rings, and the profile tiles preview each effect.
- CPU readings use mint, and GPU readings use lilac. Choose **1 min**, **5 min** or **10 min** on the power tile to change the charts and their displayed ranges together.
- The case-fan reading excludes identified pumps. Missing readings are easier to distinguish from zero.

Your profiles, lighting, cooling settings and workspaces carry over. For the look above, choose **Settings → Appearance → Aurora** and set **Rig style** to **Living**.

## Update

Use **Settings → Updates and about** or download the [Windows x64 installer](https://github.com/Heavenlystorm/airglow/releases/download/v3.2.1/Airglow-Setup-windows-x64.exe). The [standalone app](https://github.com/Heavenlystorm/airglow/releases/download/v3.2.1/Airglow.exe), [portable ZIP](https://github.com/Heavenlystorm/airglow/releases/download/v3.2.1/Airglow-3.2.1-windows-x64-portable.zip) and [checksums](https://github.com/Heavenlystorm/airglow/releases/download/v3.2.1/SHA256SUMS.txt) are also available.

[All 3.2.0 changes](https://github.com/Heavenlystorm/airglow/releases/tag/v3.2.0) · [Full install guide](https://github.com/Heavenlystorm/airglow/blob/v3.2.1/docs/FULL_INSTALL.md) · [Third-party notices](https://github.com/Heavenlystorm/airglow/blob/v3.2.1/THIRD_PARTY_NOTICES.md)
