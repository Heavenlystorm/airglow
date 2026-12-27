# Network lighting through OpenRGB

Airglow can explain selected Govee and DDP entries that already exist in the connected OpenRGB server. This is a read-only guide. It does not discover LAN devices, accept endpoints, edit OpenRGB settings, launch another server, enable LAN control, change device counts or send a test frame. Existing configured lighting routes still send through the same OpenRGB SDK worker when targeted. The OpenRGB owner can independently send commands and keepalives.

## Choosing a single owner

Use a trusted local network. Decide which OpenRGB instance owns the light before enabling any other lighting app. If you already administer an OpenRGB server, make changes there. Avoid a second server competing for the same device. The managed Airglow backend has no network enrollment screen. A server connected on this PC can still be managed by another application. A remote SDK connection puts the network configuration on that remote machine.

Airglow reports how many color positions the SDK exposes. That count can describe a set of lamps, blocks on a strip or a manually entered receiver length. A visible entry cannot prove reachability, physical LED count or successful output. Test one light at a time with its owner present. If output competes, stop the other sender or remove the duplicate in its owning application. The backend can keep a stream alive after a client stops supplying frames.

### Govee

1. Confirm the exact model and its current LAN support in [Govee’s LAN guide](https://app-h5.govee.com/user-manual/wlan-guide). Connect the light to Wi-Fi through Govee Home. Enable LAN Control in its device settings only if you intend local control.
2. The [bundled detector](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/GoveeController/GoveeControllerDetect.cpp#L22-L85) starts from manually configured entries. When those exist, OpenRGB can send a scan, wait for a model reply and open its UDP control path. An entry can remain visible even if the device never replied.
3. Check the model shown and verify the actual light. The [driver](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/GoveeController/RGBController_Govee.cpp#L47-L108) advertises Direct mode for every entry. Its [output path](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/GoveeController/RGBController_Govee.cpp#L275-L340) uses a Razer-compatible stream only for the layouts below. Other models fall back to one color slot. A missing model reply is reported separately.

| SKU | SDK positions | Layout in the pinned driver |
| --- | ---: | --- |
| H6022 | 132 | 12 columns by 11 rows, alternating direction from the bottom |
| H6046 | 20 | Two 10-position bars separated by ten empty columns |
| H612F | 12 | Linear |
| H619A | 20 | Linear |
| H70B1 | 20 | Linear |
| H607C | 174 | Linear |

This table describes the backend implementation. It does not establish vendor availability, protocol compatibility of a particular firmware revision, or physical validation.

### DDP and WLED

The [OpenRGB DDP detector](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/DDPController/DDPControllerDetect.cpp#L22-L96) uses a manually supplied name, destination, port and color count. The receiver can be WLED or another implementation. Even an entry named “WLED” provides no device identity or reachability evidence.

* For a WLED receiver, confirm the LED count in WLED and allow realtime reception. Use one matching OpenRGB DDP entry. [WLED documents port 4048](https://kno.wled.ge/interfaces/ddp/). Its [JSON interface](https://kno.wled.ge/interfaces/json-api/) also describes LED counts and live state. Airglow makes no HTTP requests to that interface.
* The [pinned sender](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/DDPController/DDPController.cpp#L143-L234) writes RGB in chunks of up to 1,440 data bytes, or 480 positions per packet. This packet size is independent of the total configured length. Multiple entries for the same address and port are grouped. Each starts at byte offset zero and their output can overlap. Use one entry per receiver.
* A grouped SDK count sums the entries and can overstate independent positions. The guide warns about overlap. The existing worker keeps its prior route and dismissal behavior. The [backend](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/DDPController/RGBController_DDP.cpp#L128-L166) can expand a single zone update into a whole-receiver frame.

## Detection boundaries

`OpenRgbControllerMeta::network_lighting()` interprets a complete SDK 5 or 6 descriptor from a local adapter on the connected server. It validates the provider-specific vendor, description, device type, mode index and flags, count, geometry, firmware fields and location format. The pilot recognizes conventional private IPv4 destinations, excludes final octets 0 and 255, and restricts DDP advice to the default port. Other setups retain normal SDK behavior without provider-specific advice. No hostname resolution occurs.

The resulting strings are static. Network locations, controller names, route IDs and firmware strings can contain private information. Avoid including raw values in public reports. The `external` field identifies a remote SDK connection only. Neither provider is eligible for Airglow's [USB channel setup](OPENRGB_ZONE_PROTOCOL.md).

## Packaging and offline checks

Airglow 3.4.1 on Windows pins an optional [OpenRGB 1.1 payload](https://github.com/Heavenlystorm/airglow/blob/v3.4.1/crates/airglow-setup/payload.lock.json). The [Linux build](https://github.com/Heavenlystorm/airglow/blob/linux-v3.4.1/installer/linux/build.py) includes the same revision with three unrelated NZXT detector labels adjusted. Static inspection found the Govee settings key and all six SKU strings, the DDP settings key and the DDP controller description in both packaged executables. The [pinned sources](https://github.com/CalcProgrammer1/OpenRGB/tree/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers) register Govee and DDP. No dedicated WLED driver was identified.

| Artifact inspected without execution | SHA-256 |
| --- | --- |
| Windows 1.1 archive verified against the installer lock | `63291726c6fc84eb479ef2ee752e97e1187f6ce9c49fd27eee40ded588a8172a` |
| Windows OpenRGB executable in that archive | `e26ae71162795a8abcfb90c05c1572a00ba06ca63b886aca57392a0138963b1e` |
| Airglow 3.4.1 x86-64 Debian package | `7cda4ffb5bcf4d33d17eb94e33273933ef56097cafdc806b2a6197a3141c7b96` |
| Linux OpenRGB executable in that package | `41d58105c7a838d4020f15cfcb67f6d197a3b7659027c958b36a462aefba8c86` |

In the source repository, `crates/airglow-core/src/openrgb/fixtures/generate.py` compiles only the provider metadata, layout and SDK serialization routines with fictional settings. See [reproduction instructions](OPENRGB_ZONE_PROTOCOL.md#persistence-and-evidence). Test packets cover all six Govee layouts, a synthetic unlisted SKU, a missing reply, single and grouped DDP entries, changed layouts, duplicate destinations and a routed SDK frame. The tests never open a LAN connection or launch OpenRGB. No physical network light was tested.
