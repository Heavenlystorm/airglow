# Airglow 3.2.0

The new Aurora Overview brings your lighting scene and hardware readings together. A ribbon above the tiles picks up the colours of your lights, the rig preview shows continuous LED rings and each profile has its own effect preview.

![Airglow 3.2.0 in Aurora showing a sample rig, profile previews and sensor charts](https://raw.githubusercontent.com/Heavenlystorm/airglow/v3.2.0/docs/screenshots/overview.png)

*The screenshot uses a sample rig and simulated readings.*

## On the Overview

- The default dashboard fits at 1280 × 720, even with the lighting setup notice visible. Narrow windows switch to two columns or one.
- Pick **1 min**, **5 min** or **10 min** on the power tile. Overview charts and their minimum and maximum readings follow the same window. You can also change it in **Settings → General → Overview history**.
- Follow the CPU in mint and the GPU in lilac. The power graph also uses solid and dashed lines to tell them apart.
- See your active profile in the quick picks even when it falls beyond the first row of profiles.

## Fixes and performance

- Sample lighting zones now have a clear label. Missing readings no longer show placeholder temperatures or zero power costs.
- The case-fan tile excludes identified pump readings. It distinguishes stopped fans from headers without an RPM reading. Fan curves and control behaviour are unchanged.
- Fixed stale graphs at high download rates and for small energy costs.
- Pausing or removing the Overview lighting tile stops unnecessary live preview requests. Airglow skips duplicate drawing for LEDs on complete fan rings.

## Upgrade

Use **Settings → Updates and about** or download the [Windows x64 installer](https://github.com/Heavenlystorm/airglow/releases/download/v3.2.0/Airglow-Setup-windows-x64.exe). Existing themes and workspaces are preserved. For the look shown above, choose **Settings → Appearance → Aurora** and set **Rig style** to **Living**.

The release also includes [Airglow.exe](https://github.com/Heavenlystorm/airglow/releases/download/v3.2.0/Airglow.exe), the [portable ZIP](https://github.com/Heavenlystorm/airglow/releases/download/v3.2.0/Airglow-3.2.0-windows-x64-portable.zip), a setup helper pack and [SHA-256 checksums](https://github.com/Heavenlystorm/airglow/releases/download/v3.2.0/SHA256SUMS.txt).

[Full install guide](https://github.com/Heavenlystorm/airglow/blob/v3.2.0/docs/FULL_INSTALL.md) · [Third-party notices](https://github.com/Heavenlystorm/airglow/blob/v3.2.0/THIRD_PARTY_NOTICES.md) · [airglowrgb.com](https://airglowrgb.com/)
