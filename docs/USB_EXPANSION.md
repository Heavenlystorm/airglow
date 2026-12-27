# USB controls and readings in Devices

This guide covers the experimental USB profiles in this source tree. Airglow has been tested with simulated devices and published protocol examples. Physical sign-off is still outstanding. One USB ID can represent several products or a switch setting on one controller.

## Check a device

1. Open **Devices → USB controllers**. The compact view calls this section **USB**. A row can identify a product, show available readings or offer a specific action. A missing control can mean the interface, firmware, operating system or current owner differs.
2. Keep any software responsible for cooling in place. If it needs this device, skip direct access. Do not unload a kernel driver or stop a fan service to make the button work. Close competing lighting applications only when they have no cooling or input duties.
3. For a lighting test, check the selected physical port, chain size and current profile. Start with one port and a dim, distinctive solid colour. Use the confirmation in Devices. Check the real lights yourself. A sent command or an acknowledgement cannot establish the visible result.
4. Use **Stop** to end monitoring or a live lighting session. A one-time change can persist. Stop cannot undo a write already in progress. Never assume that closing Airglow restores the last effect. Record the original state before testing.
5. A rescan invalidates previous selections. Reselect the device before another action. Record only observed results in [a hardware report](HARDWARE_TESTS.md). Include the firmware and connection type where known, without a serial number or device path.

These controls do not create an automatic startup action, scene binding, fan curve or permanent device mapping. Existing OpenRGB discovery and Linux hardware monitors have their own behaviour. Do not use any experimental reading for cooling decisions.

## The first 14 controller IDs

| USB | What to expect | Limits |
| --- | --- | --- |
| 264A:232C, 232D, 232E, 233A | [Thermaltake SWAFAN EX](USB_THERMALTAKE.md) port colours with a periodic refresh | Only the TT LEDFanBox. A LedBox can have the same ID. At most three fans per chain and six in total. |
| 1E71:201D | [NZXT N7 Z790](USB_NZXT.md) one fixed colour per selected NZXT header | Requires firmware 1.1.0 and a four-channel reply. The raw count byte still needs confirmation on this board. Standard ARGB headers stay untouched. |
| 0CF2:A106 | Lian Li UNI FAN SL Redragon, one fixed colour per selected port | SL protocol only. Check the port and the full fan count. |
| 0C70:F00E, F010, F012 | [Aqua Computer](USB_0C70.md) D5 NEXT, farbwerk 360 and high flow NEXT sensor inputs | No lighting or pump commands. |
| 3904:F001 | ARCTIC Fan Controller, up to ten RPM readings | Existing monitor or passive input. |
| 1532:0F3C | Razer PWM PC Fan Controller, up to eight RPM readings | Windows status requests or an existing monitor. Linux requires a matching driver for native readings. |
| 0C70:F00F, 1E71:200C, 1E71:2016 | farbwerk nano, NZXT N7 Z590 and Z690 identification | No device commands. The missing report layouts and routing need verification. |

### Lian Li UNI FAN SL Redragon

Check for the original SL controller on interface 1. The similarly named SL-Infinity N uses a different protocol. Airglow checks vendor usage FF72:A1 and the E0 report layout, including a 353-byte output, before sending anything. Each of four ports accepts one to four fans with 16 LEDs per fan. The colour is scaled to the shared LED limit and sent in red, blue, green order. The update ends with a controller-wide latch. Watch the other ports as well. Persistence and the effect on unrelated ports need physical checks.

The [protocol](https://github.com/lewisgibson/FanControl.LianLi/blob/58b0befd02ffaf4b962cccc991753cac500d161e/docs/protocol.md), [lighting profiles](https://github.com/lewisgibson/FanControl.LianLi/blob/58b0befd02ffaf4b962cccc991753cac500d161e/docs/lighting.md) and [independent hub notes](https://github.com/kleju13/camless/blob/5aa1ddbd35c1f61a3d7757a83d7685dc3e33f8e4/docs/protocol.md#lian-li-uni-hubs) inform this path. A106 is covered by packet tests. The exact physical descriptor still needs confirmation.

## Cooling and power readings

- The [ARCTIC driver](https://docs.kernel.org/hwmon/arctic_fan_controller.html) describes pushed reports. Airglow only reads. The [Razer driver](https://docs.kernel.org/next/hwmon/razer_pwm_pc_fan_controller.html) and [owner descriptors](https://github.com/openrazer/openrazer/issues/1809) distinguish the controller interface from keyboard functions. Windows requests RPM only. No speed, PWM or mode changes are sent.
- [NZXT Kraken](USB_NZXT.md) 1E71:3008, 300C, 300E and 3014 can report temperature and speeds with the correct interface and revision. The Plus V2 uses a different report length. There is no display, pump or lighting command here.
- Thermaltake 264A:2329 requires an exact TTI model response of `TTI-2000DH3FCP-3` for direct monitoring. The [protocol](https://github.com/AwkEng/thermaltake-psu/blob/588120152948b0813a47c1c10e6baa34361c419f/docs/PROTOCOL.md) distinguishes temperature and fan status from configuration. The app does not request the serial number or change power settings.
- A matching Linux hardware monitor can provide temperatures and RPM for [ASUS Ryujin II and III](https://docs.kernel.org/hwmon/asus_rog_ryujin.html) 0B05:1988 and 1AA2, and [AORUS Waterforce X](https://docs.kernel.org/hwmon/gigabyte_waterforce.html) 1044:7A4D. For the [Galahad II Vision](USB_LIANLI_MONITOR.md) 0416:7395, a personal Lian Li Linux 1.4.1 session must already be running. Its cached RPM readings can lag.
- For supported controllers, an existing local [LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/tree/v0.9.6/LibreHardwareMonitorLib/Hardware/Controller) feed takes precedence over direct requests. Airglow omits ambiguous or stale values. A remote monitor cannot establish ownership of a local USB device.

## Lighting and peripherals

**Windows Dynamic Lighting.** [Windows](https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/lighting-dynamic-lamparray) must already expose an available RGB LampArray. Airglow uses one foreground colour, without enabling a service or taking background priority. Changing focus can release the lights. Match both the physical interface and the expected device type.

- [ASUS](https://www.asus.com/us/support/faq/1051416/) 0B05:1A92 and 1A94 Harpe Ace, 1B04 Falchion RX Low Profile, 1B3F Azoth Extreme and 1B7E Falchion Ace HFX need the corresponding Windows lighting mode.
- [Klipsch ProMedia Lumina](https://support.klipsch.com/hc/en-us/articles/42017388782356-Klipsch-Control-Lighting-Features) 18B5:0070 requires the single speaker lamp on interface 5. Airglow leaves the audio controls alone.
- [Razer Barracuda X Chroma](https://github.com/openrazer/openrazer/issues/2704#issuecomment-5208996279) 1532:0574 requires six RGB lamps on interface 3. Both earcups mirror the colour. [Owner observations](https://github.com/openrazer/openrazer/issues/2704#issuecomment-5813709298) support this layout. A raw Linux LampArray write is outside this profile.

**Creative Sound BlasterX Katana.** 041E:3247, interface 4, firmware 2.6.220401.080 and the active Personal profile are required. The switch can persist. It only turns the existing pattern on or off. Do not change profiles or run another controller during this operation. If interrupted, check the saved switch before retrying. The profile query and write are separate operations. See the [protocol notes](https://github.com/therion23/KatanaHacking/blob/e0ca3cbbd3a17a4d93b60c474321cf5d7508a84a/USB.md) and [independent implementation](https://github.com/emaspa/frugalRGB/blob/b31e0a255046fdc3742856323d90a8b88028a2b1/crates/frugalrgb-core/src/controllers/katana.rs).

**Other peripherals.** [SteelSeries Rival 3 Gen 2](USB_STEELSERIES.md) supports a one-time zone colour. [HyperX Pulsefire Haste Wireless](USB_HYPERX.md) and the [Glorious Model O− receiver](USB_GLORIOUS.md) offer manual battery checks. A receiver can retain an earlier reading. Wait one minute between requests.

**Linux with an existing driver or service.** See [OpenRazer](USB_OPENRAZER.md) for supported static lighting and battery routes, [Corsair VOID](USB_VOID.md) for microphone position and selected battery readings, and [Eruption](USB_ERUPTION.md) for two ROCCAT battery broadcasts. OpenRazer sync must be off and stay off during the operation. Changing it concurrently can affect other devices. Airglow does not launch these services.

## Optional OpenRGB access

Thirteen [Keychron](USB_KEYCHRON.md) and twenty [Logitech](USB_LOGITECH_TESTS.md) IDs have guides for the existing detector. They require a successful protocol handshake. Standard VIA or a matching USB name alone is insufficient. A wireless receiver has its own ID. Existing detector behaviour can include layout reads, idle-timer changes, lighting takeover or a repaint on wake.

The Linux package keeps these 33 templates outside the active rule directory. For example, `airglow --usb-setup 046D:C09A` prints instructions to inspect one product, opt in until reboot and undo the change. It does not install anything. Access covers matching non-boot raw HID interfaces for every unit of that product in the active local seat. Other installed rules can already grant access. The template does not enable or disable the OpenRGB detector. Windows uses the existing bridge without these Linux permissions.

For an offline inventory use `--print-usb-review` on a console build. The output describes compiled capabilities, not attached hardware. `--print-native-usb-ids` retains its existing meaning. `--print-hidraw-ids` lists the additional direct HID access candidates. These lists must not be added together as counts of tested devices.
