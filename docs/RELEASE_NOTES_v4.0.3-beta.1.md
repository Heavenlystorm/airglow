**This Windows beta adds an optional Onboard LEDs output for ASUS Aura motherboards.** If the three ARGB headers work but the lights on the back of your board stay dark, you can now try controlling them separately. Your existing header assignments stay in place.

[Download the portable Windows x64 ZIP](https://github.com/Heavenlystorm/airglow/releases/download/v4.0.3-beta.1/Airglow-4.0.3-beta.1-windows-x64-portable.zip) · [SHA-256 checksums](https://github.com/Heavenlystorm/airglow/releases/download/v4.0.3-beta.1/SHA256SUMS.txt)

### Check the lights

1. Extract the ZIP to a new folder. The portable app shares your normal settings. Back up `%APPDATA%\Airglow-rs\config.json` before testing. When it’s safe to stop your running copy, choose **Quit** from the tray and start the extracted **Airglow.exe**.
2. Open **Devices → Set up LEDs → Onboard LEDs**. Choose **Add to layout → Add output**. If the option is missing, choose **Rescan**. Airglow only offers the zone when the controller reports a compatible layout.
3. With lighting on, choose **Check lights · 6 s**. For one color position, look for green for three seconds, then blue for three seconds. The ARGB headers should keep playing their own scene.
4. To remove the zone, select **Leave this output unused**. To return to your installed version, quit the portable app and open your usual copy.

### Feedback

The driver has passed simulated USB tests. We still need a physical check on the Z890-Plus WiFi. Please tell us in [issue #22](https://github.com/Heavenlystorm/airglow/issues/22) whether the option appeared, what the rear lights did and whether all three headers kept working. If the option is missing, include the exact board model and the ASUS USB ID shown in Airglow. Please omit serial numbers and device paths.

The Windows downloads are unsigned. This beta leaves [Windows Stable](https://github.com/Heavenlystorm/airglow/releases/latest) and [Linux Stable](https://github.com/Heavenlystorm/airglow/releases/tag/linux-v4.0.2) at 4.0.2.
