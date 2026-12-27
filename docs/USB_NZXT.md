# NZXT motherboard lighting and Kraken readings

These experimental paths have been checked offline against public descriptors, protocol documentation and owner reports. There has been no physical Airglow test on these devices. All IDs below use vendor `1E71`.

## N7 Z790 lighting

Choose a single solid color for each selected **NZXT_RGB1–4** header. Every attached light on that header receives the same color. The two separate 5 V ARGB headers stay outside this path. [NZXT specifies](https://support.nzxt.com/hc/en-us/articles/37693799549211-N7-Z790-Specs) up to five NZXT devices and 40 LEDs per proprietary header.

Leave direct lighting off if CAM or another application is using the device. Keep your existing cooling setup running. There is no automatic restoration of the previous effect. Related [Hue 2 hardware](https://github.com/liquidctl/liquidctl/blob/main/docs/nzxt-hue2-guide.md) can retain its setting while powered. Persistence through power loss and flash behavior on this board are unknown. Use deliberate static changes only.

### What must match

- USB `201D`, device release `0101`, manufacturer `NZXT, Inc.`, product `NZXT Motherboard`, HID interface 0, usage `FF00:0001`. Every report below is 64 bytes including its ID. [Linux USB descriptors](https://github.com/liquidctl/liquidctl/issues/650) and a [Windows N7 Z790 report](https://github.com/kleju13/camless/issues/105) corroborate this identity.
- Firmware request `10 01` requires reply `11 01` with version 1.1.0 at bytes 17–19. The lighting information request `20 03` requires reply `21 03` indicating **four** channels at byte 14. Offsets start at zero. These are information requests. They leave firmware and configuration unchanged.
- The [owner’s test](https://github.com/kleju13/camless/issues/105#issuecomment-7611943823) confirms four individually controllable headers on firmware 1.1.0. The public report lists the decoded accessories and omits the raw channel-count byte. The four-channel check is intentionally conservative. A board reporting another count stays unavailable even if four of its ports look familiar. Operation after a cold start or reconnect remains unverified in Airglow.

The output uses the numbered report `2A 04`. Bytes 2 and 3 repeat one header bit (`01`, `02`, `04` or `08`). Bytes 4–6 select fixed mode with `00 32 00`, bytes 7–9 hold green, red and blue, and bytes 55–59 contain `00 01 00 08 03`. All remaining bytes are zero. The literal `08` is part of the preset. It does not specify a user-configurable LED count. No broadcast, animations, per-pixel streaming, fan command or save command is provided.

The [tested camless version](https://github.com/kleju13/camless/blob/v0.6.2-beta.2/src/drivers/smart_device2.rs) identifies this PID and header map. Its [packet documentation and tests](https://github.com/kleju13/camless/blob/v0.6.2-beta.2/src/drivers/hue2.rs) agree with the 2023 RGB controller format in [liquidctl](https://github.com/liquidctl/liquidctl/blob/03f0ba61ef198ebffa8f621d7e52f2e905c148f0/liquidctl/driver/smart_device.py). Liquidctl covers related standalone controllers. Its protocol alone does not establish support for a motherboard.

### Boards awaiting evidence

`200C` and `2016` are tentative [N7 Z590 and N7 Z690 identifications](https://hyperb1iss.github.io/hypercolor/hardware/compatibility/#nzxt). Both entries are unverified. NZXT lists two proprietary headers and separate 5 V and 12 V headers on the [Z590](https://support.nzxt.com/hc/en-us/articles/37657453951515-N7-Z590-Specs) and [Z690](https://support.nzxt.com/hc/en-us/articles/37693508967323-N7-Z690-Specs). Neither candidate enables the N7 queries or a color packet. A matching USB descriptor, revision, lighting-only protocol and independent header verification are still needed.

## Kraken coolant and RPM

These readings are for display. Keep the existing cooling controller in charge. A direct status request uses USB output and must be avoided when another application owns the cooler. On Linux, prefer the existing kernel driver. The kernel can refresh a stale sample with a status request when a sensor file is read. There is no need to change driver bindings or install a second controller.

| PID and model | Product descriptor | USB releases accepted for direct status | Bytes with ID | Linux hwmon |
| --- | --- | --- | ---: | --- |
| `3008` Kraken Z3 | `NZXT KrakenZ Device` | [0500](https://github.com/liquidctl/liquidctl/issues/79), [050B](https://github.com/kleju13/camless/issues/121) | 64 | `z53` |
| `300C` Kraken Elite (2023) | `NZXT Kraken Elite` | [0102](https://github.com/liquidctl/liquidctl/issues/627), [0200](https://github.com/liquidctl/liquidctl/issues/650), [0201](https://github.com/kleju13/camless/issues/42) | 64 | `kraken2023elite` |
| `300E` Kraken Base (2023) | `NZXT Kraken Base` | [0100](https://github.com/liquidctl/liquidctl/issues/756), [0200](https://github.com/liquidctl/liquidctl/issues/739) | 64 | `kraken2023` |
| `3014` Kraken Plus V2 | `NZXT Kraken Plus V2` | [0100](https://github.com/liquidctl/liquidctl/issues/835) | 512 | No confirmed match |

The direct path requires interface **1** and usage `FF00:0001`. The manufacturer string is `NZXT Inc.` for Z3 and Base, and `NZXT, Inc.` for Elite and Plus V2. Interface 0 is excluded. The [Base descriptor](https://github.com/kleju13/camless/issues/29) shows 64-byte status reports. [Plus V2 reports](https://github.com/kleju13/camless/issues/136) use 512 bytes for this exchange despite having unrelated shorter report IDs. Treat each device separately.

A direct query is `74 01` followed by zeros. Only a full-length `75 01` response is accepted. Reject unsolicited `75 02` and acknowledgements such as `FF 01`. [A Plus V2 owner](https://github.com/liquidctl/liquidctl/issues/933) measured false temperatures when acknowledgements were treated as status. No initialization, speed, interval, RGB, display or memory commands are used here.

| Reading | Byte offsets including ID | Linux sensor |
| --- | --- | --- |
| Coolant | 15 whole °C, 16 decimal tenths | `temp1_input` in thousandths of °C |
| Pump | 17–18 little-endian rpm | `fan1_input` |
| Fan | 23–24 little-endian rpm | `fan2_input` |

The decoder discards an invalid temperature or an entirely blank sample. It omits unavailable `FFFF` speeds and preserves zero rpm on an otherwise valid sample. Zero alone cannot distinguish a stopped fan from an empty connector. Device identifiers and duty fields are ignored. Compare the [kernel implementation](https://github.com/torvalds/linux/blob/db3c96defaffa7eee2778ea84c1d3a0884f6ed10/drivers/hwmon/nzxt-kraken3.c), [liquidctl status reader](https://github.com/liquidctl/liquidctl/blob/a170630d2f09151497d9daf3ccdeecb8922bf958/liquidctl/driver/kraken3.py) and [Z3 test measurements](https://github.com/liquidctl/liquidctl/blob/a170630d2f09151497d9daf3ccdeecb8922bf958/tests/test_kraken3.py). The existing X3 path is documented separately in [Kraken telemetry](KRAKEN_TELEMETRY.md).

## Offline checks

The test fixtures in `crates/airglow-core/src/lighting_usb/nzxt/` contain only public HID report descriptors from [N7 Z790](https://github.com/kleju13/camless/issues/105) and [Kraken Base](https://github.com/kleju13/camless/issues/29) reports. Protocol tests use synthetic samples and the public Z3 measurement fields with identifying bytes removed. Set `AIRGLOW_NO_HARDWARE=1` and run `cargo test --locked -p airglow-core --lib lighting_usb::` for the offline suite.
