# Configuring local OpenRGB lighting channels

A channel can report zero positions until its owner sets the number of attached LEDs. Airglow keeps the channel in the inventory even if every channel is empty. The user must select a channel, enter a count and confirm each change. Discovery, reconnect, saved Airglow layout changes and effects never submit a size.

## Interpreting a descriptor

* `OpenRgbZoneInfo.setup.configured_leds` is the reported count. `led_count` is the number of streaming slots. A firmware-effect-only channel can have many physical LEDs and just one color slot.
* SDK flags distinguish an effects-only size (bit 0), a configurable size (bit 1) and a manually set size (bit 12). A deliberate zero can carry bit 12. This flag only reports the current OpenRGB state.
* Preserve segment names, ranges and types, plus SDK 6 segment maps and flags. Custom, segmented and matrix layouts stay out of channel setup. Existing streaming routes still use their original zone indices. A complete frame can span empty channels. A missing nonempty channel prevents a full-controller frame.
* `meta.link` separates the advertised server version from the negotiated stream version. Direct or custom activation requests are distinguished from the mode actually observed in a descriptor. A requested mode or a successful SDK call cannot prove that physical LEDs lit up.

## Previewing saved layout assignments

`inventory_routes` resolves a list of saved IDs against an ordered inventory without opening a socket. The editor and hardware worker use the same matching rules. Each `route_zones` entry pairs the inventory slot with the original SDK channel numbers and their saved ID indices. A preview has generation zero. The hardware worker binds its own plan to the current connection.

An older ID can name a device by model alone, or point to a former path for a device that now has a unique serial. An explicit path or serial binding takes precedence over a model-only group. Compare the assignments of existing saved IDs before and after adding a sibling. If one would move or disappear, preserve the current assignments or require the user to resolve the conflict. An unmatched path must never silently select a different unit with the same model.

## Reviewed channel shapes

These are software limits for the pinned drivers. They do not predict the number of LEDs attached or the electrical capacity of the wiring. Use each product's own wiring and power limits. A conflicting layout, missing unique serial, duplicate path or serial, virtual or remote controller, native USB owner, dismissed target or unverified server prevents setup. On Linux the local USB identity comes from the numeric hidraw device's sysfs link. Missing metadata fails closed.

| Model | USB VID/PID | Eligible outputs | Maximum per output | Additional constraint |
| --- | --- | --- | ---: | --- |
| Corsair Lighting Node Pro | `1b1c:0c0b` | 1–2 | 204 | Both headers must match the driver layout |
| Corsair Lighting Node Core | `1b1c:0c1a` | 1 | 204 | The second slot in the common driver must remain empty |
| Nollie 8CH | `16d2:1f01` | 1–8 | 126 | Original product ID only |
| Nollie 16CH | `3061:4716` | 1–16 | 256 | Original product ID only |
| Razer Chroma Addressable RGB Controller | `1532:0f1f` | 1–6 | 80 | [240 combined](https://insider.razer.com/razer-support-45/more-2-or-3-at-the-same-time-razer-chroma-addressable-rgb-controller-38931). Multiple devices or any dismissed channel block the shared six-channel report |

The [Razer detector](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/RazerController/RazerControllerDetect.cpp#L464) identifies interface zero before pairing two interfaces. For this controller, Airglow requires a single `mi_00` marker on Windows. On Linux it checks the [USB interface number](https://github.com/torvalds/linux/blob/master/drivers/usb/core/sysfs.c) on the parent of the resolved HID node. If the interface is missing, malformed or different, change the length in OpenRGB and rescan.

The SDK adapter checks the vendor, name, description, firmware format, HID path, mode capabilities and every original header's name, shape, offsets, flags and range. `resize_limit` accounts for the counts on other channels. Recheck it on submission. A supported family or a plausible maximum alone cannot authorize a change.

The [Corsair](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/CorsairLightingNodeController/RGBController_CorsairLightingNode.cpp#L298-L381) and [Nollie](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/NollieController/RGBController_Nollie.cpp#L125-L201) setup paths rebuild the SDK channel buffers for the listed models. [Razer](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/RazerController/RazerController/RGBController_RazerAddressable.cpp#L235-L265) sends all six lengths together. Its descriptor exposes the backend's resulting buffer sizes. It cannot verify the device's response to that shared report.

## When a controller needs every active channel

For the five drivers above, add **every output with a nonzero LED count** to the layout. Leaving one of these outputs removed or unassigned pauses streaming for that controller, including test colors and blackout. Its previous colors can remain visible. Restoring a removed channel and adding it to the layout can complete the route. An output with zero streaming positions needs no frame.

The rule follows the pinned drivers' behavior.

* The [Nollie full update](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/NollieController/RGBController_Nollie.cpp#L156-L201) ends with a [separate commit](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/NollieController/NollieController.cpp#L137-L168) on the 8CH. The 16CH sorts its [physical channel map](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/NollieController/NollieDevices.cpp#L15-L41) and includes a [flag packet](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/NollieController/NollieController.cpp#L188-L207) even when that channel is empty. Individual zone updates cannot guarantee this sequence.
* [Razer](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/RazerController/RazerController/RGBController_RazerAddressable.cpp#L235-L281) rewrites all six counts during setup. Updating one zone also sends a controller-wide color frame.
* [Corsair](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/CorsairLightingNodeController/RGBController_CorsairLightingNode.cpp#L375-L417) can commit an individual zone. Entering Direct mode updates both slots. A resize also rebuilds the shared color buffer.

`requires_full_frame` checks the driver type, vendor, model and description against these exact profiles and rejects conflicting USB IDs. A Linux HID path can restrict streaming when no USB ID is available. That path alone cannot authorize setup. Other drivers retain their existing routing behavior.

`has_full_route` checks each active index, offset and count. The writer also verifies each frame's saved ID and accepts no missing or empty input. It fits each existing channel's colors to the reported count separately, applies its color order and sends one controller frame (1050). This keeps the next header aligned after a resize while the local layout still has its older length. The writer never invents colors for an omitted output. It suppresses mode activation, per-zone packets (1051) and positional fallback on an incomplete route, including after a reconnect or return from native USB ownership.

These are SDK packet guarantees. Loopback tests use simulated controller descriptors and cannot prove that a particular firmware revision displayed or latched a frame.

## Removed outputs and older profiles

The same matcher handles current IDs, older path keys, serial-backed routes and saved model-only removals. Discovery captures path aliases once. Restoring a channel checks the current inventory and the IDs retained in the layout and removal list. It refuses overlapping matches, an ambiguous physical identity and a model-wide removal that could also restore another known device. The caller removes only the returned IDs. Removing a channel from the layout does not send a zero count to OpenRGB.

## One confirmed operation

1. The existing worker receives an `OpenRgbResizeRequest` carrying the observed controller and its inventory token. A stale snapshot, in-flight probe, unchanged count or out-of-range value stops here. The OS owner callback must verify the live local and peer socket addresses. A loopback address, port number or server name alone is insufficient.
2. On the same connection, read every descriptor in normal SDK 5 order. This drains preceding indexed activity and checks the inventory. Older SDKs retain their existing streaming path. Changes require the reviewed SDK 6 server.
3. Negotiate SDK 6, obtain the unique device ID list, read the target by server-assigned ID and check its identity and every channel. Recheck the connection owner and abort if a new event is already waiting, even if only part of its header has arrived. Packet 1000 uses that ID and two little-endian 32-bit integers for the zero-based channel index and count.
4. Require the matching successful ACK, read the target again, check the exact requested size and manual flag, check sibling lengths and offsets and confirm the same device IDs. A configuration notification cannot substitute for these reads. Return to SDK 5 and read all descriptors again before accepting a new inventory and rebuilding routes.
5. The transaction shares a 500 ms I/O deadline. A disconnect, unexpected packet, stale layout, failed acknowledgement or mismatched readback invalidates the connection. Airglow never sends a compensating write or retries the command. If the count may have changed, rescan, inspect the reported length and make a fresh decision.

## Persistence and evidence

The [pinned OpenRGB 1.1 source](https://github.com/CalcProgrammer1/OpenRGB/tree/8e16de27858cf2be6af54a33ce003df74cb9fd3e) handles the packet in [NetworkServer.cpp](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/NetworkServer.cpp#L2826-L2883). It calls the controller's resize path and then `SaveConfiguration`. OpenRGB owns `Configuration.json` in its configuration directory. Airglow does not edit this file. The ACK and descriptor readback cannot establish that the write reached disk. Recheck the count after restarting the managed backend on a test rig before claiming persistence on a specific machine.

[ProfileManager.cpp](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/ProfileManager.cpp#L904-L1032) retains manually configured local entries. The [load path](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/ProfileManager.cpp#L1306-L1437) can match HID entries across path changes using serial and other controller properties. A unique, non-placeholder serial is therefore mandatory. Changes to model, firmware or zone ranges can prevent restoration.

The 20 sizing fixtures contain packet 1 bodies from the pinned SDK 5 and 6 serializers, before and after a size change for each of the five reviewed models. The harness compiles the original OpenRGB setup routines with synthetic identities. On the Lighting Node Pro, the second header changes from zero to 12 positions and the first stays empty. On the Razer, an in-memory recorder captures the six channel lengths that would reach the USB boundary. No USB device is opened.

The harness exercises the upstream save path for all five models in one temporary profile. A fresh process checks restoration for each matching unit and rejection of a different serial. Ten additional fixtures cover network lighting descriptors. The separate socket test below uses a Lighting Node Pro. None of these tests uses an installed service or the owner's files.

From the repository root, use a Visual Studio developer shell with `cl` or a C++ compiler on PATH. The generator verifies the local source archive by SHA-256 before compiling its temporary harness. Normal Rust tests use the checked-in bytes and require neither the archive nor a C++ compiler.

The isolated Linux package builder runs the serializer with `--check` and the loopback test against the pinned source tree already used to build the bridge. The fixture verifies a digest over the 28 original source files before compiling. It compares all 30 SDK descriptors byte for byte without replacing them. The generator and `AIRGLOW_OPENRGB_SOURCE` accept either that tree or the verified archive.

```powershell
$env:AIRGLOW_NO_HARDWARE = '1'
python crates/airglow-core/src/openrgb/fixtures/generate.py PATH_TO_OPENRGB_TAR_GZ
cargo test --locked --offline -j 1 -p airglow-core --lib openrgb:: -- --test-threads=1
```

The tests use in-memory data and isolated loopback peers. They cover parsing, identity and model restrictions, a successful transaction, stale inventories, rejection, interruption, incorrect readback and the absence of replay. They do not verify device firmware, actual LED output, access to the installed profile directory or a real service restart.

## Exercising the pinned C++ server handlers

The optional `pinned_cpp_server_roundtrip` test runs the real Airglow client against selected OpenRGB 1.1 C++ routines. Both supported OS packages use the same source revision, `8e16de27858cf2be6af54a33ce003df74cb9fd3e`. The generator requires an archive whose SHA-256 is `92839b6703e2ff1355adb374dfc92666489fcbe3ac2ed721fa6f0ef1e44845c1`. It performs no downloads.

Use a Visual Studio developer shell with MSVC and Python 3 on Windows. Linux needs `python3` and `c++` with C++17 and pthreads. Qt and the installed OpenRGB service are unnecessary. Set an absolute archive path because Cargo starts the test in the crate directory.

```powershell
$env:AIRGLOW_NO_HARDWARE = '1'
$env:AIRGLOW_OPENRGB_SOURCE = (Resolve-Path PATH_TO_OPENRGB_TAR_GZ).Path
cargo test --locked --offline -j 1 -p airglow-core --lib openrgb::zone_protocol::pinned_cpp_server_roundtrip -- --ignored --exact --nocapture --test-threads=1
```

`fixtures/loopback.py` selects the [packet listener](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/NetworkServer.cpp#L1232-L1589), [controller worker](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/NetworkServer.cpp#L1078-L1167), [reply and ACK routines](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/NetworkServer.cpp#L3562-L3717) and [asynchronous change queue](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/NetworkServer.cpp#L4152-L4409). The harness substitutes one fictional Lighting Node Pro, an in-memory registry and a temporary profile directory. It waits for the controller worker to enter the upstream condition-variable wait before publishing its ephemeral IPv4 loopback port. This prevents a test startup race where the first request can arrive before the worker starts waiting. The listener accepts one client and the peer process has a 15-second timeout.

The client and server independently check the exchange.

1. Airglow negotiates SDK 5, identifies itself and enumerates two empty channels at controller index 0. It repeats the inventory check before setup.
2. The same socket negotiates SDK 6 and resolves index 0 to ID 1282. Airglow reads that descriptor, sends exactly one packet 1000 for channel index 1 and count 12, then reads the controller and ID list again.
3. The server records six SDK 6 ACKs for requests 40, 0, 1, 1000, 1 and 0. Airglow checks their device IDs and status. The server also checks that it queued one configuration change, packet 1150 with reason 3. Its delivery can race the ACK. The change notification never replaces explicit readback.
4. Airglow switches back to SDK 5, rereads slot 0 and sees the manual flag and 12 positions on the second header. A new process loads the temporary profile, rejects a different serial and restores the matching controller.

This proof runs on Windows and Linux without starting a packaged daemon. It exercises selected pinned handlers with a synthetic owner check. It cannot certify OS service ownership, real profile permissions, physical device behavior or the installed backend's lifecycle.
