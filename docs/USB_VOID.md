# Corsair VOID headset status on Linux

Airglow reads two kinds of information already held by the Linux `hid-corsair-void` driver. **Microphone up or down** describes the physical boom position. It cannot tell whether the microphone is muted. **Battery percentage** is available only on the wireless model below, when the receiver has a usable reading. Airglow never opens an audio device, reads an input event, sends a USB command or changes headset settings through this integration.

| USB ID | Kernel model | Status available |
| --- | --- | --- |
| `1B1C:1B2A` | VOID USB | Microphone position |
| `1B1C:0A17` | VOID PRO USB | Microphone position |
| `1B1C:0A51` | VOID ELITE Wireless | Microphone position and battery |
| `1B1C:0A52` | VOID ELITE USB | Microphone position |

The [Linux 6.13 driver table](https://github.com/torvalds/linux/blob/v6.13/drivers/hid/hid-corsair-void.c#L767-L817) identifies these specific variants. The [kernel interface documentation](https://kernel.org/doc/Documentation/ABI/testing/sysfs-driver-hid-corsair-void) describes the read-only `microphone_up` status. The driver needs to be present and bound on your system. No new driver, service, group membership or raw HID access is required by Airglow.

## Reading a headset

Select the headset in Devices and request a reading. The result is a snapshot of the driver's most recent report. If the receiver has no connected headset, the driver can [return no position](https://github.com/torvalds/linux/blob/v6.13/drivers/hid/hid-corsair-void.c#L316-L325). Reconnect the headset, rescan, and request a fresh reading. Only one device with the selected USB ID can be connected. Reconnecting invalidates an old selection.

**A missing battery value does not mean zero.** The driver [warns that charging can inflate the reported percentage](https://github.com/torvalds/linux/blob/v6.13/drivers/hid/hid-corsair-void.c#L26-L33). Airglow omits the percentage while charging, while the battery status is unknown, or if the reported values conflict. A valid microphone position can still be shown.

## Identity and data checks

Discovery groups the kernel's USB HID interfaces by their physical USB parent and checks both USB identity fields and the driver links. It reads no headset status during discovery. A query rechecks the selected kernel instance before and after the sample. Missing, changed or ambiguous identities and competing position reports fail closed. No interface number or persistent serial number is assumed.

For the wireless receiver, the matching [driver power supply](https://github.com/torvalds/linux/blob/v6.13/drivers/hid/hid-corsair-void.c#L650-L684) must belong to the same HID instance. Airglow checks the [manufacturer, scope, presence and status](https://github.com/torvalds/linux/blob/v6.13/drivers/hid/hid-corsair-void.c#L284-L307). It accepts a [capacity from 0 to 100 percent](https://docs.kernel.org/power/power_supply_class.html) when discharging and 100 percent when full.

Tests cover exact USB IDs and synthetic kernel entries, including mismatched drivers, duplicate units, disconnected receivers, malformed values and wireless battery scope. No physical headset test was performed.
