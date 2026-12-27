# Thermaltake SWAFAN EX lighting

This is an experimental, opt-in lighting path for the five-port **TT LEDFanBox**. It has been checked against upstream packet construction and published field reports. Airglow has not been tested with these physical controllers.

## Before enabling

- Use only with SWAFAN EX RGB fans on the matching USB controller. Count 20 LEDs per fan. Limit each cable to one, two or three fans and the entire controller to six, including any connected fans outside the selected ports. These are Thermaltake’s limits for the [EX12](https://thermaltake.com/products/swafan-ex12-rgb-pc-cooling-fan-tt-premium-edition-3-pack) and [EX14](https://thermaltake.com/products/swafan-ex14-rgb-pc-cooling-fan-tt-premium-edition-3-pack). The software cannot inspect physical cabling.
- Reserve the whole box for one application. Leave this option off if TT RGB PLUS, OpenRGB or another tool needs the box, especially for fan or pump control. Keep the existing cooling solution running.
- Identify the box and each selected physical port. Configure the full attached chain on each one. Initialization applies to the controller. Direct packets address only selected ports, but preservation of effects on other ports is unverified.
- Stopping refresh may bring back the controller's built-in effect after several seconds. There is no promise to restore a previous effect or to leave the lights off. Airglow's protocol has no fan-speed command, nonvolatile save, effect scan or restore command.

## Which USB IDs qualify

The [device directory](https://signalrgb.com/devices/) lists both `ThermalTake LedBox` and `ThermalTake LEDFanBox` for these IDs. Directory labels and suffixes alone cannot identify the interface. A literal `LedBox` product string fails the gate. The [pinned OpenRGB detector](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/ThermaltakeRiingController/ThermaltakeRiingControllerDetect.cpp#L116) already registers `264A:232B`. Airglow excludes that ID, the Riing Quad IDs and the rest of the selector range from this path.

| VID:PID | Evidence and limits |
| --- | --- |
| `264A:232C` | [Windows 11 test](https://gitlab.com/CalcProgrammer1/OpenRGB/-/merge_requests/3623) reports successful per-LED frames on controllers 1–3, including 232C. The [independent Linux project](https://github.com/molthun/tt-rgb-plus-linux/tree/88eced9564147a4dd0d38a96f0da8b1679f2d349) reports mode `24` on 232B and 232C. |
| `264A:232D` | Controller 3 in the same [Windows test](https://gitlab.com/CalcProgrammer1/OpenRGB/-/merge_requests/3623). This report is from a proposed change, separate from the bundled detector. |
| `264A:232E` | **Inferred from the selector family.** Matching USB headers and product information for 232B–E on one host. No direct lighting trial on this exact ID was found. |
| `264A:233A` | A [Linux field report](https://github.com/molthun/tt-rgb-plus-linux/pull/1#issuecomment-5484561653) describes two serial-less boxes, firmware 5.0.1, 193-byte writes, visible RGB and reversion after refresh stops. The USB revision and HID usage remain unverified. Firmware 5.0.1 represents a different field from the USB revision. |

Thermaltake assigns controller numbers 1–16 by DIP switch in its [EX12 installation guide, page 2](https://file.thermaltake.com/file/qig/SWAFAN_EX12_RGB_manual.pdf#page=2) and [TT RGB PLUS manual, page 9](https://file.thermaltake.com/file/qig/TT_RGB_PLUS_2_0_User_Manual.pdf#page=9). The Windows report maps 1–3 to 232B–D. In the [four-box USB dump](https://linux-hardware.org/?probe=7390b3b652&log=lsusb), the printed device, configuration, interface, HID header and endpoint fields for 232B–E match exactly after removing bus addresses and substituting the PID. All show TT, LEDFanBox, USB revision 1.00, no serial, interface 0, and a 27-byte HID report descriptor. Its contents are unavailable. A 64-byte USB endpoint packet size does not establish a HID report length.

Airglow requires `TT`, `LEDFanBox`, USB revision `0100`, interface 0, usage page `FF00`, usage `0001` and a 193-byte unnumbered output including hidapi's leading zero. The [AIDA64 HID dump for the related 2261](https://forums.aida64.com/topic/8350-thermaltake-riing-quad-not-showing-up-for-option-on-sensor-panel-but-detected-in-physical-devices) shows that usage, 65-byte input including ID and 193-byte output. These are conservative runtime requirements inferred from the family. An unknown or mismatched descriptor must stay inactive. A PID or a serial-less enumeration index cannot distinguish two identical units.

## Wire behavior and validation

The [OpenRGB transport](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/ThermaltakeRiingController/ThermaltakeRiingQuadController/ThermaltakeRiingQuadController.cpp#L99-L151) and [Linux implementation](https://github.com/molthun/tt-rgb-plus-linux/blob/88eced9564147a4dd0d38a96f0da8b1679f2d349/tt_rgb_plus.py) agree on the following framing.

1. Initialize once on the selected handle after consent and validation. Send `00 FE 33` padded with zeroes to 193 bytes.
2. Send `00 32 52 pp 24` followed by 20, 40 or 60 green/red/blue triples and fresh zero padding to 193 bytes. The one-based physical port `pp` is 1–5. Refresh a held color every two seconds on selected ports only.
3. Pair each full write with a bounded read before the next write on the box. Accept only the matching command echo and status `FC`, allowing a leading zero. The [233A field report](https://github.com/molthun/tt-rgb-plus-linux/pull/1#issuecomment-5484561653) directly documents `32 52 FC`. The initialization status `FE 33 FC` is a conservative expectation from the [older TT command table](https://moshimoshi0.github.io/ttrgbplusapi/controllers/riing-plus.html). It still needs confirmation for this family. Reject a timeout, mismatch or other status and stop the session. A matching echo cannot confirm which port lit or even that an LED is attached.

The offline comparison compiled the original initialization, mode and channel methods from OpenRGB `8e16de27858cf2be6af54a33ce003df74cb9fd3e` with inert I/O. All 30 reference reports matched the Rust encoder for each accepted PID, spanning five ports and three lengths with distinct RGB components. Four [published 233A telemetry fixtures](https://github.com/andrelindhe-create/tt-rgb-plus-linux/blob/0b5d26429acb6916aa069e83c026e9ab7b801e44/tests/test_protocol.py) were rejected as acknowledgments. These checks cover protocol behavior in software. They cannot establish firmware compatibility, the effects of initialization on attached devices or physical routing.
