# Logitech HID++ 2.0 lighting replay

These tests exercise OpenRGB 1.1 at revision `8e16de27858cf2be6af54a33ce003df74cb9fd3e`. They establish which reports the pinned code sends to simulated devices. **Zero physical devices were tested.** The 20 reviewed IDs in `hardware/logitech.json` are fixture inputs. A matching ID alone cannot establish feature support, safe handoff or working RGB.

## Results

The Windows MSVC and Linux GCC runs agreed on the following observations. Every positive fixture used synthetic IRoot replies, device type and wired product ID. The lighting pages were chosen from the reviewed inputs. None were read from a real peripheral.

| Advertised features | Fixtures | Observed Direct mode behavior |
| --- | ---: | --- |
| `8071` | 2 | Two simulated clusters per mouse. Static colors used a zero storage mask, whose treatment by real firmware is unclear. |
| `8070` and `8080` | 8 | One usable zone admitted the controller. Per-key output used 64-byte reports with up to 14 colors per packet and a flush. |
| `8071` and `8081` | 10 | The adapter prepared the clusters in RAM, sent per-LED updates in batches of up to four and committed the frame. |

The tests compared **1,013 individual RGB values and addresses across 242 color packets** with the corresponding adapter entries. These totals describe the fixtures only. A 17-key response deliberately crosses a packet boundary. The upstream keyboard layouts can include unaddressed placeholders, known side strips or positions outside that synthetic response. Neither adapter size nor packet count measures the number of physical LEDs.

All 20 missing-feature cases and all 20 empty-feature cases stopped at discovery. The eight `8080` cases without a zone passed [the low-level probe](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/LogitechController/LogitechHIDPP20Controller/LogitechHIDPP20Controller.cpp#L3738-L3759) but failed [the detector's condition for creating an RGB controller](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/LogitechController/LogitechControllerDetect.cpp#L1283-L1306). No lighting command was accepted during these 48 negative tests. Separate controls exercise `8070` zones alone, `8081` alone, a shared `8080` handle, both alternate `8081` preparation paths and explicit driver shutdown.

## Interpreting the reports

The main fixtures advertise `8070` version 7 or `8071` version 4. The two pages assign different meanings to the same byte.

| Page and function | Payload byte 12 | Evidence |
| --- | --- | --- |
| `8070`, function 3 | `0` selects RAM, `1` selects RAM and EEPROM, `2` selects EEPROM. The field was added in version 2. | [Logitech Color LED Effects v7, pp. 6–7 and 23](https://drive.google.com/file/d/1vdRwDOmaDpHwusJoDsGxe2Q4XBmNr1bb/view), [OpenLogi 8070](https://openlogi.org/en/hidpp/features/x8070-color-led-effects) |
| `8071`, function 1 | Bit 0 selects RAM, bit 1 selects EEPROM and bits 2–3 select the power mode. `0x01` requests RAM only at full power. `0x00` selects neither storage target. | [Logitech RGB Effects v4, pp. 11–12, table 9](https://drive.google.com/file/d/1lecrJQgAC7wnXlo8PEnwVSb3L0GioALG/view), [OpenLogi 8071](https://openlogi.org/en/hidpp/features/x8071-rgb-effects) |

The pinned [fallback per-cluster primer](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/LogitechController/LogitechHIDPP20Controller/RGBController_LogitechHIDPP20.cpp#L2476-L2531) passes a Boolean named `persist` to the effect writer. On `8071` the emitted value is `0x01`. The [effect-card and keyboard-family paths](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/LogitechController/LogitechHIDPP20Controller/LogitechHIDPP20Controller.cpp#L4339-L4475) send the same value. All three paths requested RAM only. No tested cluster effect requested an EEPROM write.

An alternate version-zero `8071` fixture received the same flags. This establishes that the driver does not gate these requests by feature version. The version 4 document cannot establish every older firmware's interpretation. [Independent G515 observations](https://github.com/mevdschee/logirgb/blob/main/research/8071-rgb-effects.md#L255-L300) support RAM-only `0x01` and leave `0x00` unresolved.

Two more controls cover G502 X PLUS (`C095`) variations. A [published device trace](https://github.com/Ahmedxsaad/g502-hub/blob/main/docs/protocol.md#L755-L765) reports that a static effect's fourth parameter of `2` can produce error `05`. The mock returned that error and the adapter still completed the update sequence. Another [device report](https://github.com/CharlExMachina/LibreHub/blob/main/docs/G502X-PROTOCOL.md#freestyle) describes an eight-position `8081` path. A separate simulation exercised that layout. Emitting a packet alone cannot prove visible output.

## Activity before the first SDK update

The [pinned detector](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/LogitechController/LogitechControllerDetect.cpp#L1302-L1329) can start the driver's own [power manager and event watcher](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/LogitechController/LogitechHIDPP20Controller/LogitechHIDPP20Controller.cpp#L6433-L6515). Four additional tests start those original driver threads against an in-memory queue. No SDK mode change or color update is requested in these tests.

| Synthetic input | Observed behavior |
| --- | --- |
| `8071` and `8081`, idle and sleep timers of 60 and 300 seconds | The initial power checks only queried the device. |
| Same features, both timers read back as zero | The driver requested a timer change to 60 and 300 seconds during startup. |
| Same features, idle event followed by wake | The driver claimed software control, issued two RAM-only cluster primers and committed a black per-key frame. |
| Generic `8070` and `8080` keyboard with optional `1D4B` status | A simulated reconnect caused a per-key update and flush. This input demonstrates a branch in the driver. It does not establish that a specific wired model advertises `1D4B`. |

The eight wired `8070` and `8080` fixtures without the optional status page requested neither watcher. The [timer handling](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/LogitechController/LogitechHIDPP20Controller/LogitechHIDPP20Controller.cpp#L7395-L7438) and [idle policy](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/LogitechController/LogitechHIDPP20Controller/LogitechHIDPP20Controller.cpp#L6913-L6963) explain the zero-timer behavior. These are conditionally triggered writes, so filtering outgoing SDK frames alone cannot guarantee a passive detector.

## Side effects and limits

- **Lighting control can change power policy.** [Logitech RGB Effects v4, pp. 26–31](https://drive.google.com/file/d/1lecrJQgAC7wnXlo8PEnwVSb3L0GioALG/view) defines software control flags `03` as host ownership of both effects and power modes. Function 7 with selector `01` sets the timers. The document gives no guarantee about timer retention across power cycles. The [pinned driver](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/LogitechController/LogitechHIDPP20Controller/LogitechHIDPP20Controller.cpp#L7497-L7525) expects a power cycle to reset them. [PeriHub's notes](https://github.com/hex-dump/perihub/blob/main/docs/protocols/logitech-keyboard-lighting.md#0x8071-rgb-effects) treat the change as device storage and avoid it. Neither interpretation guarantees recovery of the previous policy on the tested models.
- **Claim and restoration are separate.** In these `8071` fixtures, the first update claimed software control, set power mode and sent idle and sleep timers. The adapter's ordinary destruction closed each handle without emitting a software-control release. Calling the driver's [Shutdown](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/LogitechController/LogitechHIDPP20Controller/LogitechHIDPP20Controller.cpp#L3837-L3895) explicitly before destruction did emit it. [Destruction sets teardown pending](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/LogitechController/LogitechHIDPP20Controller/LogitechHIDPP20Controller.cpp#L230-L268) before [acknowledged sends check that flag](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/LogitechController/LogitechHIDPP20Controller/LogitechHIDPP20Controller.cpp#L576-L590). These tests cannot prove restoration of an existing hardware profile.
- The harness compiles the original Logitech driver, RGB adapter and keyboard layout manager plus the exact detector eligibility expression. In-memory doubles replace HID, logging, idle settings, the receiver watcher and the generic threaded RGB base. The 20 registry fixtures invoke the first update explicitly. The four autonomous controls above use the pinned driver threads. No test launches the OpenRGB service or discovers USB nodes. The separate `FF43`/very-long handle and combined handle are simulated. The mock supplies synthetic replies to the primary path. It cannot certify OS routing or firmware behavior.
- The information and per-key replies are generated in memory. There is no physical keystroke, profile or mapping data. No receiver, Bluetooth, Centurion or accessory behavior is inferred. The tests omit optional onboard-profile pages, so devices advertising those features may have additional side effects.

## Reproduce

From the repository root set `AIRGLOW_NO_HARDWARE=1`. Run `python -BS -m unittest discover -s tools/openrgb-trial -p "test_*.py"` for fast registry and detector-gate checks.

Use `python -BI tools/openrgb-trial/logitech/check.py --data PATH` for the C++17 replay. Use a Visual Studio developer shell on Windows or a C++17 compiler on Linux. `--compiler g++` and `--work-dir PATH` are optional. Supply the directory containing the existing `openrgb-8e16de2.tar.gz` archive. The [trial's source lock](OPENRGB_TRIAL.md) checks SHA-256 before staging selected files into a temporary directory. The tool checks the packaged source pins, compiles only the mock executable and prints a JSON report. It performs no downloads, installation or hardware access.
