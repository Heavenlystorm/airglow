# Aqua Computer USB monitoring

Airglow can decode sensor readings for three products with USB vendor ID `0C70`. It recognizes a fourth by name. **All four lighting outputs stay under their existing owner.** No pump, fan, alarm, display or saved profile changes are required.

| USB ID | Product | Lighting hardware | Passive HID input |
| --- | --- | --- | --- |
| `0C70:F00E` | [D5 NEXT](https://shop.aquacomputer.de/Water-Cooling/Pumps-Accessories/Pumps/D5-NEXT-pump::3785.html?language=en) | Pump illumination and a shared RGBpx or aquabus port | 158 bytes. Coolant temperature, pump speed and optional fan speed |
| `0C70:F00F` | [farbwerk nano](https://aquacomputer.de/handbuecher.html?file=tl_files/aquacomputer/downloads/manuals/farbwerk_nano_english.pdf) | One RGBpx channel, up to 90 positions | Identity only. No verified report layout |
| `0C70:F010` | [farbwerk 360](https://shop.aquacomputer.de/Monitoring-and-Controlling/farbwerk-for-RGBpx/farbwerk-360::3798.html?language=en) | Four RGBpx channels, up to 90 positions each | 182 bytes. Four physical temperature inputs |
| `0C70:F012` | [high flow NEXT](https://shop.aquacomputer.de/product_info.php?language=en&products_id=3953) | Ten built-in LEDs and an external RGBpx port | 164 bytes. Flow, coolant and optional external temperature, water quality and conductivity |

The [Linux 6.18 driver](https://github.com/torvalds/linux/blob/v6.18/drivers/hwmon/aquacomputer_d5next.c) identifies the three monitored products. The [USB ID Repository](https://usb-ids.gowdy.us/read/UD/0c70?sort=rid) documents the nano ID. The nano and 360 are distinct products. The older farbwerk (`F00A`) and OCTO (`F011`) are outside this decoder.

## Reading status

HID input report `01` arrives periodically without initialization. Check the exact vendor, product and input report length. Match the HID collection and skip other interfaces. Lengths and offsets include the report ID at byte zero. All words below are big-endian. The decoder rejects a blank or erased firmware word at `0x0d` and ignores the serial number. Closing a passive reader requires no restore command.

| Product | Status offsets | Conversion |
| --- | --- | --- |
| D5 NEXT | `0x57` coolant, `0x74` pump, `0x67` fan | Temperature in hundredths of °C, speeds in rpm. Zero fan speed can also mean no fan is attached |
| farbwerk 360 | `0x32`, `0x34`, `0x36`, `0x38` | Four probes in hundredths of °C. Software inputs starting at `0x3a` are ignored |
| high flow NEXT | `0x51` flow, `0x55` coolant, `0x57` external, `0x59` quality, `0x5f` conductivity | Divide by 10 for L/h, 100 for °C and %, and 10 for µS/cm |

Temperature words are signed. Disconnected probes return `0x7fff`. A 360 with all four probes disconnected yields an empty reading list. Water quality depends on the configured coolant thresholds. Conductivity is shown within the manufacturer's 2–200 µS/cm measuring range. See the [high flow NEXT manual, sections 8 and 10](https://aquacomputer.de/handbuecher.html?file=tl_files/aquacomputer/downloads/manuals/high_flow_NEXT_en.pdf).

On Linux, corresponding hwmon device names are `d5next`, `farbwerk360` and `highflownext`. The latter exposes flow, quality and conductivity as `fan1_input`, `fan2_input` and `fan3_input`. Treating those values as RPM would give false readings. The [published high flow capture](https://github.com/detrophy/aqdctl/blob/main/highflow/85-live-readings-01.log) records `2065`, `8683` and `177` alongside the status report. These mean 206.5 L/h, 86.83% and 17.7 µS/cm. Temperature files use thousandths of °C. All values here are for display only.

## Why lighting stays off limits

The reviewed OpenRGB [baseline](https://github.com/CalcProgrammer1/OpenRGB/tree/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers) and [trial source](https://github.com/CalcProgrammer1/OpenRGB/tree/be4e3c0f38e12f425b4c9a89775046df6ddb4f0f/Controllers) yielded no native registration for these IDs. Independent evidence establishes hardware lighting and some onboard effect settings. It does not establish a safe, temporary, per-position frame and release sequence.

- [D5 NEXT protocol notes](https://github.com/hirparak/aquapx/blob/main/re/PROTOCOL.md) place RGB fields on HID interface 1 in the 809-byte feature report `03`, alongside pump and fan settings. The vendor-specific interface has no verified live RGB frame in those notes.
- [high flow NEXT report map](https://github.com/detrophy/aqdctl/blob/main/highflow/LAYOUT.md) places RGB settings in a 682-byte feature report that also controls alarms, current limits and the signal output. An alarm can be configured to shut the computer down.
- [AquaControl's farbwerk 360 notes](https://github.com/raffaele-90/aquacontrol/blob/main/PROTOCOL.md) describe previewing a full 1666-byte configuration on HID interface 1 before a separate save command. That changes controller slots and routing. A preview is insufficient evidence for repeated pixel streaming or safe handoff. No equivalent nano layout was verified.
- The [360 manual, section 10.9](https://aquacomputer.de/handbuecher.html?file=tl_files/aquacomputer/downloads/manuals/farbwerk_360_english.pdf) and nano manual describe AMBIENTpx. A [public troubleshooting guide](https://docs.signalrgb.com/troubleshooting/brand-specific/aqua-computer/) describes preconfigured zones and a single software owner. It does not specify frame bytes, rate limits, exit or reconnect behavior. Airglow never reconfigures those zones or stops the manufacturer's service.

A future lighting driver needs evidence for the exact variant, firmware, interface, initialization, packet format, timing, power limits, exclusive ownership, disconnect and restoration behavior. Never stream configuration reports or send a save command to test a suspected lighting path.

## Offline verification

The pure decoder is in `crates/airglow-core/src/lighting_usb/family0c70.rs`. Its tests use selected field values from the [liquidctl protocol reference](https://github.com/liquidctl/liquidctl/blob/main/docs/developer/protocol/aquacomputer.md), [liquidctl test data](https://github.com/liquidctl/liquidctl/blob/main/tests/test_aquacomputer.py) and the high flow capture above. They cover model separation, malformed packets, missing probes, signed temperatures, stopped outputs and unit conversion. Set `AIRGLOW_NO_HARDWARE=1` and run `cargo test --offline --locked -p airglow-core family0c70` from the source checkout. No physical device testing is claimed.
