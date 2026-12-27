# OpenRazer on Linux

Airglow uses an already running [OpenRazer](https://openrazer.github.io/) user daemon for one battery reading or one static color on the exact models below. It needs no extra HID permissions. It never starts OpenRazer or sends raw USB commands through this integration.

## Before applying a color

**The color may persist in OpenRazer and on the device.** Apply only if you accept replacing the previous effect. Airglow has no undo for this action. You can choose a different effect in your usual OpenRazer client afterward.

1. Connect only one unit of the selected model. Keep OpenRazer running in your own Linux session.
2. Disable effect synchronization in your OpenRazer client. Leave it disabled while applying the color. Keep other applications from changing the device or sync setting at the same time. Airglow refuses to proceed if sync is enabled or cannot be checked.
3. In Devices, select the device, choose one color and confirm the change. The Naga X action targets the scroll wheel alone. The other five models use their standard device lighting effect. Brightness stays under OpenRazer control.

If a request times out, check your device and OpenRazer before trying again. An effect can be saved before a failure. Airglow sends at most one color request and never refreshes it, retries it or replays it on reconnect or resume. A successful response means the daemon handled the request. Physical output is unverified.

## Static color models

All IDs in this guide use USB vendor `1532`. These links point to the reviewed OpenRazer v3.12.5 daemon and corresponding kernel drivers.

| Product ID | Device and target | Driver path |
| --- | --- | --- |
| `0096` | [Naga X](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/hardware/mouse.py#L1345-L1367), scroll wheel only | [Separate wheel and thumb-grid attributes](https://github.com/openrazer/openrazer/blob/v3.12.5/driver/razermouse_driver.c#L6670-L6693) and [wheel selector](https://github.com/openrazer/openrazer/blob/v3.12.5/driver/razermouse_driver.c#L4865-L4923) |
| `00C7` | [Pro Click V2 Vertical Edition](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/hardware/mouse.py#L2081-L2099), wired | [Mouse lighting](https://github.com/openrazer/openrazer/blob/v3.12.5/driver/razermouse_driver.c#L1117-L1132) |
| `02B0` | [Huntsman V3 Pro Mini](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/hardware/keyboards.py#L662-L680) | [Keyboard backlight](https://github.com/openrazer/openrazer/blob/v3.12.5/driver/razerkbd_driver.c#L2848-L2867) |
| `02B9` | [BlackWidow V4 Mini HyperSpeed](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/hardware/keyboards.py#L1156-L1174), wired | [Keyboard backlight](https://github.com/openrazer/openrazer/blob/v3.12.5/driver/razerkbd_driver.c#L2848-L2867) |
| `0F12` | [Raptor 27](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/hardware/monitor.py#L9-L21) | [Accessory lighting](https://github.com/openrazer/openrazer/blob/v3.12.5/driver/razeraccessory_driver.c#L644-L653) |
| `0F17` | [Tomahawk ATX](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/hardware/accessory.py#L265-L278) | [Accessory lighting](https://github.com/openrazer/openrazer/blob/v3.12.5/driver/razeraccessory_driver.c#L644-L653) |

The Naga X [wheel method](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/dbus_services/dbus_methods/nagahexv2.py#L274-L302) is `razer.device.lighting.scroll.setScrollStatic`. Its separate left-side method is never invoked. The other five use [razer.device.lighting.chroma.setStatic](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/dbus_services/dbus_methods/chroma_keyboard.py#L279-L307). Both methods take three byte arguments in RGB order. Both emit an effect event, update the daemon's saved state, then attempt the driver write. These drivers select `VARSTORE` for static effects. Persistence across a power cycle depends on the device.

## Battery models

Choose the device in Devices and request a reading. OpenRazer may query the hardware, so an asleep or disconnected device can be unavailable. Only one matching unit may be connected. The answer is a sample from the daemon and can go stale. There is no continuous battery polling. A reading never changes lighting.

The table follows the [OpenRazer v3.12.5 release](https://github.com/openrazer/openrazer/releases/tag/v3.12.5) and its [supported-device list](https://openrazer.github.io/#devices). Each reviewed ID has both a battery method in its daemon class and a corresponding kernel attribute. A wired entry identifies a rechargeable model attached over USB.

| Product ID | Device and connection |
| --- | --- |
| `0083`, `0094` | [Basilisk X HyperSpeed and Orochi V2 receiver](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/hardware/mouse.py#L1300-L1337) |
| `00A5`, `00A6` | [Viper V2 Pro](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/hardware/mouse.py#L1541-L1566) wired and wireless, respectively |
| `00B6`, `00B7` | [DeathAdder V3 Pro](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/hardware/mouse.py#L1620-L1647) wired and wireless, respectively |
| `00C0`, `00C1` | [Viper V3 Pro](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/hardware/mouse.py#L2025-L2052) wired and wireless, respectively |
| `00C5`, `00C7` | [DeathAdder V3 HyperSpeed wireless and Pro Click V2 Vertical Edition wired](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/hardware/mouse.py#L2055-L2099) |
| `02B9` | [BlackWidow V4 Mini HyperSpeed wired](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/hardware/keyboards.py#L1156-L1174) |

The kernel registers `charge_level` for the [nine grouped mouse IDs](https://github.com/openrazer/openrazer/blob/v3.12.5/driver/razermouse_driver.c#L6959-L6987), [Pro Click](https://github.com/openrazer/openrazer/blob/v3.12.5/driver/razermouse_driver.c#L7114-L7128) and [BlackWidow](https://github.com/openrazer/openrazer/blob/v3.12.5/driver/razerkbd_driver.c#L5257-L5274). The daemon [converts the raw byte to percent](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/dbus_services/dbus_methods/mamba.py#L8-L36). The [mouse](https://github.com/openrazer/openrazer/blob/v3.12.5/driver/razermouse_driver.c#L1559-L1595) and [keyboard](https://github.com/openrazer/openrazer/blob/v3.12.5/driver/razerkbd_driver.c#L643-L681) read paths can return zero after a failed transfer. Like the [daemon's battery notifier](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/misc/battery_notifier.py#L61-L72), Airglow discards zero and −1. It also rejects nonfinite values and percentages outside the positive range of one byte. A genuinely empty battery may therefore show as unavailable. No charging-state claim is made.

## Isolation and identity

Airglow uses the standard local Linux session socket under `/run/user/<uid>`, excluding privileged sessions, alternate bus addresses and remote endpoints. It resolves the [OpenRazer session service](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/dbus_services/service.py#L40-L57) with [D-Bus GetNameOwner](https://dbus.freedesktop.org/doc/dbus-specification.html#bus-messages-get-name-owner), verifies the same user and directs every OpenRazer call to the existing unique owner with automatic service activation disabled.

The daemon's [getDevices](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/daemon.py#L122-L133) returns object identifiers based on serials. They are used temporarily as path components on this local bus. Airglow checks [getVidPid](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/hardware/device_base.py#L139-L155) for every object and requires one unique match. It checks the selected object and owner again before returning a battery reading or sending a color. No serial, object path or raw service error appears in the result. A malformed inventory, more than 32 devices, duplicate matches, changed ownership, missing method or two-second timeout fails the request.

OpenRazer [defaults to effect sync](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/daemon.py#L280-L289). Airglow requires [getSyncEffects](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/daemon.py#L404-L427) to return false twice. It never changes that setting. Between checks, Airglow rechecks the local USB selection, looks for competing applications and verifies the daemon and selected device again. After the final sync check, Airglow checks only cancellation and the deadline before sending one color request.

Keep other lighting clients closed while applying a color. Linux can hide process details, and OpenRazer checks sync and sets a color in separate operations. Another client enabling sync in between could still [propagate an effect to peers](https://github.com/openrazer/openrazer/blob/v3.12.5/daemon/openrazer_daemon/hardware/device_base.py#L1256-L1270).

Airglow trusts the current user's daemon for identity, settings and telemetry. A program running as that user could impersonate the daemon or report incorrect values. Airglow never uses a reading to authorize control or identify a device across sessions.

## Other reviewed IDs

Of 34 Razer candidates outside the separate PWM controller, 16 appear in the v3.12.5 daemon. Five other recognized IDs lack this battery route — `0096`, `00B2`, `02B0`, `0F12` and `0F17`. The remaining 18 have no exact release match — `004D`, `0075`, `023E`, `02B1`, `02C9`, `051A`, `051C`, `051E`, `051F`, `0548`, `055A`, `055C`, `055E`, `0567`, `056F`, `0574`, `0F28` and `0F2C`. The [reviewed development snapshot](https://github.com/openrazer/openrazer/blob/d2ef6275b0a4b8accc30df10993dd0c2ed7f26dd/daemon/openrazer_daemon/hardware/monitor.py#L24) adds the `0F28` monitor. OpenRazer's [power_supply integration proposal](https://github.com/openrazer/openrazer/pull/2868) is absent from both reviewed versions.

The six lighting IDs overlap the eleven battery models on `00C7` and `02B9`. This yields 15 distinct products. `00B2` has neither reviewed action.

## Offline verification

The six release lighting fixtures, daemon endpoints and corresponding kernel branches were checked against Airglow's selected method and RGB arguments. An isolated run of the release setters used memory-backed files and observers for 256 colors on each device. All 1,536 cases selected the intended attribute and three RGB bytes. The simulated Naga X wheel change left the thumb grid untouched. Enabling sync in the simulation produced a peer event for each model, including the Naga X. Airglow's mock tests reject enabled, unknown or changing sync and cover cancellation and an uncertain reply.

The offline audit checked all 16 matching [release driver fixtures](https://github.com/openrazer/openrazer/tree/v3.12.5/pylib/openrazer/_fake_driver) and fed the original percentage conversion an in-memory value from −1 through 255 for each eligible ID. The 2,827 simulated values agreed with the Rust reader's acceptance and conversion checks. Mock tests also covered duplicate devices, malformed paths, service changes and removal. No running OpenRazer service or physical device was involved.
