# Airglow for Linux

Airglow 4.0.0 includes a native Linux desktop app. Pick **one installer** for your system. Once you have the file, installation and the first launch work offline.

| Your desktop | File to open |
| --- | --- |
| Ubuntu 22.04 or newer, Debian 12 or newer, or a compatible desktop | [Download .deb](https://github.com/Heavenlystorm/airglow/releases/download/linux-v4.0.0/Airglow-Setup-4.0.0-linux-x86_64.deb) |
| Fedora or a compatible RPM desktop | [Download .rpm](https://github.com/Heavenlystorm/airglow/releases/download/linux-v4.0.0/Airglow-Setup-4.0.0-linux-x86_64.rpm) |

Airglow targets x86-64 desktops with glibc 2.35 or later. Package tests use Ubuntu 22.04, Debian 12 and Fedora 44. Other distributions with the same package format can differ. These packages are unsigned. Compare the SHA-256 of your download with `SHA256SUMS` on the [Linux 4.0.0 release page](https://github.com/Heavenlystorm/airglow/releases/tag/linux-v4.0.0). Do not bypass a signature requirement on a managed PC.

1. Open the file with your desktop's software installer. Choose **Install** and approve the system prompt. If it opens as an archive, use **Open With** to select your software installer.
2. Launch **Airglow** from the applications menu as your normal desktop user. The installer includes the runtime libraries, OpenRGB bridge and USB access rules. The app reads available sensors from Linux. The optional USB profiles below can require a matching kernel driver, a running user service or a separate permission step.
3. Choose **Lighting**, **Fans** or **Sensors**. **Devices** shows what was detected. Use **Ctrl + K → Setup guide** to return at any time.

To explore first, launch **Airglow Preview**. It has a separate profile with a sample PC and simulated readings. It never writes to devices, starts a bridge or changes your real setup.

## Find your dashboard after an upgrade

**Chapters** is the default in 4.0. Airglow adds a **Cooling** workspace on the first launch with the old default design, Aurora, if a slot is available. Use **Overview → Workspaces** to reopen a saved layout. Other selected designs stay active. Choose **Settings → Appearance → Aurora** to return to the previous look. To add Cooling manually, create a workspace using the **Cooling** template.

## Match the drawing to your PC

Open **Lighting** and arrange the zones. Choose a case, desk or portable layout, or use **Auto-place**. Select a zone to change its mount, drag it or use the arrow keys to make small adjustments. Use **Done** to keep your arrangement or **Cancel** to restore the previous one. These controls affect the drawing and spatial lighting. They leave wiring, LED counts and controller assignments intact.

## Device support

| Function | What to expect |
| --- | --- |
| USB lighting | Airglow talks to supported NZXT and ASUS Aura devices directly. The included OpenRGB service discovers other compatible controllers. A device can expose only a single color or a subset of its zones. |
| Temperatures and fans | Airglow reads [Linux hardware monitoring data](https://docs.kernel.org/hwmon/sysfs-interface.html) exposed by the kernel. A missing value stays unavailable. Motherboard fan speeds are read-only. Supported USB hubs can use manual fan curves. Auto-tune is unavailable with Linux sensors. Keep a working firmware cooling profile. |
| Desktop | X11 and Wayland windows, per-user sign-in and a tray on compatible desktops. Without a tray, Airglow opens a window. Screen ambience and desktop idle detection require X11 in this build. Audio ambience uses an available PulseAudio-compatible playback monitor. |
| Sleep and wake | With logind, Airglow requests a short delay to park fans before sleep. After waking it waits for fresh temperature data before lowering the handover setting. |

Airglow uses product-specific [USB access rules](https://openrgb.org/udev.html) for the active desktop session. A recognized USB ID alone does not establish support. The installer does not grant system-wide access to raw I/O or motherboard SMBus devices. Some internal RGB controllers, DIMMs and GPUs will therefore be unavailable. Never run Airglow as root.

### Additional USB profiles

Open **Devices → USB controllers** to check [exact interfaces, firmware and supported actions](USB_EXPANSION.md). A sensor reading does not imply lighting or fan control. Keep any software responsible for cooling in place. The optional OpenRazer, Eruption and Lian Li integrations use an existing session. Airglow does not start those services.

The default rules include selected, interface-specific HID permissions. The package also carries 33 inactive [Keychron](USB_KEYCHRON.md) and [Logitech](USB_LOGITECH_TESTS.md) templates in `/opt/airglow/optional-usb`. Use `airglow --usb-setup 046D:C09A` with your own exact product ID to read the instructions, scope, risks and removal steps. This command makes no changes. The permission applies to all matching units for the active desktop user until reboot. A receiver can use a different USB ID and already have access. The existing OpenRGB detector still needs a compatible protocol.

## Set up the lights on an output

In **Devices**, choose **LEDs** or **Set up** beside the controller. Check the physical output and choose the attached part or enter a custom count. Parts that repeat the same signal use **Mirrored**. Choose **In series** when the signal continues through successive parts.

Airglow offers count changes only on selected controllers when it can verify its own local server and profile. If you run OpenRGB separately, set the count there and rescan. Check both ends of the strip or fan chain before saving the local layout. Check again after restarting. Airglow never sends the saved count automatically.

**Devices → Hardware report** lets you review and copy selected observations. Nothing is sent to GitHub automatically. Include the test date and steps if you choose to share it. The [hardware finder](https://airglowrgb.com/supported-hardware/?platform=linux#finder) lists Linux evidence separately.

## If a device is missing

- Check **Settings → Sensors and devices**. If the connection is still starting, let the first scan finish. Close other lighting apps that are controlling the same device, then select **Rescan**. For a USB device, reconnect it if needed. If access is still pending, sign out and back in.
- **No devices** means the included lighting service is running and has no compatible lights to report. Reconnect a light and select **Rescan**. You can try **Airglow Preview** while you wait.
- If an OpenRGB SDK server already listens on `127.0.0.1:6742`, Airglow connects to it and leaves it running on exit. Otherwise the included service starts and stops with Airglow. A different program occupying that port can prevent discovery. The included server has its own profile.
- If there are no temperatures, check **Devices** for available readings and the selected temperature source. **Use Linux sensors** returns a custom connection to the local default. Demo readings and cached temperatures never drive real fan settings.
- A desktop with no system tray can use the normal window. To exit completely, choose **Ctrl + K → Quit Airglow**.

## NZXT Control Hub startup

On the five-port NZXT Control Hub (`1e71:2022`), Airglow checks live reports at launch and skips detection if they confirm the fan setup. Missing or unclear reports trigger one detection pass. You can keep your existing USB fan curves.

## Upgrades and removal

The update checker only offers Linux installers of the same type you installed. Choose **Stable** for normal updates. Select **Beta** to include prereleases, even after installing a beta manually. Choose **Release notes** in Updates to find the matching `SHA256SUMS` file. Compare the package checksum before opening the installer.

Quit Airglow and open the newer installer of the same type. To remove it, use your desktop's software manager. Your settings stay in `~/.config/airglow/` or the corresponding XDG configuration directory, including the private `OpenRGB/` and `Preview/` subfolders. The app lives in `/opt/airglow`. Licenses and source versions are in `/usr/share/licenses/airglow` on all three systems. Desktops that keep local documentation also include this guide in `/usr/share/doc/airglow`.

The same documentation directory includes [lighting setup](LIGHTING_CHANNELS.md), [hardware reports](HARDWARE_TESTS.md) and [Kraken readings](KRAKEN_TELEMETRY.md). Some distributions omit optional documentation.

The separate Linux sources archive is for maintainers. It contains the app, the [OpenRGB](https://codeberg.org/OpenRGB/OpenRGB) and hidapi-hotplug sources, the hybrid-controller patch, build scripts and matching Ubuntu library sources. The desktop installer is self-contained.
