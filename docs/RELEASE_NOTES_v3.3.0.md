# Airglow 3.3.0

Pick **Lighting**, **Fans** or **Sensors** on first launch. Airglow checks which devices and services it can reach and suggests a next step. Existing profiles open as usual. Press **Ctrl + K** and search for **Setup guide** to run the checks at any time.

![Airglow setup guide with a sample rig and connection checks](https://raw.githubusercontent.com/Heavenlystorm/airglow/v3.3.0/docs/screenshots/setup-guide.png)

## Try a sample PC

The 3.3.0 installer adds **Airglow Preview** to the Start menu. If you updated inside Airglow, run `.\Airglow.exe --preview` from the app folder. Portable ZIP users can open `Preview.cmd` after extraction. You can experiment with lighting, edit profiles and explore the fan controls alongside your normal installation. Hardware output stays off. Edits go into a separate preview profile.

## Everyday controls

- See which lighting zones an effect will change. Save new profiles with the colours you picked and review replacements in Studio.
- Search sensors by name, device or unit. See which readings are already pinned to Overview. Cached, simulated and missing readings are labelled.
- Check your temperature source before tuning fans. Review a proposed curve before replacing a saved one. Auto-tune keeps pumps and other untested outputs out of the sweep and stops if live readings disappear.
- Configure sensor and OpenRGB connections with **Apply** and **Revert**. After connecting a controller, choose **Rescan** to refresh the setup guide.

## Reliability

- After an overheat, Airglow keeps requesting full speed on the fans it controls until each affected sensor reports a temperature below its limit. A cached reading or a cooler reading from another component cannot clear the override.
- Restoring a rig or manually importing 1.x settings saves a local recovery copy first. Use **Settings → Backup and diagnostics → Restore previous setup** to undo the most recent import. Your local server addresses and OpenRGB connection preference stay in place.
- Multiple backups saved in the same second get separate filenames. Switching to Compact or Theater cancels pending confirmations.
- The updater keeps the selected release channel fixed during a check, download or staged update. A failed settings save pauses the restart so you can retry.
- To exit completely when Windows hides the tray icon, press **Ctrl + K**, search for **Quit Airglow** and confirm. Your usual window-close preference stays in place.

## Install or upgrade

Choose **Quit Airglow** in the system tray before upgrading. Run the [Windows x64 installer](https://github.com/Heavenlystorm/airglow/releases/download/v3.3.0/Airglow-Setup-windows-x64.exe). Clear **Set up sensors, fan control and OpenRGB** to keep existing hardware services unchanged. You can add the managed tools later in **Settings → Sensors and devices**. Upgrading keeps your sign-in preference.

[Portable ZIP](https://github.com/Heavenlystorm/airglow/releases/download/v3.3.0/Airglow-3.3.0-windows-x64-portable.zip) · [Standalone app](https://github.com/Heavenlystorm/airglow/releases/download/v3.3.0/Airglow.exe) · [SHA-256 checksums](https://github.com/Heavenlystorm/airglow/releases/download/v3.3.0/SHA256SUMS.txt) · [Full install guide](https://github.com/Heavenlystorm/airglow/blob/v3.3.0/docs/FULL_INSTALL.md) · [Third-party notices](https://github.com/Heavenlystorm/airglow/blob/v3.3.0/THIRD_PARTY_NOTICES.md)
