# Contributing hardware data

A controller identifies a USB device that Airglow can open. A component describes the lights attached to a channel. A test records what someone observed on one system. Keep these records separate. For example, an LL120 three-pack may connect to a Lighting Node Pro for lighting and a motherboard header for speed. The fan’s LED count cannot establish controller support or fan control.

## Choose a contribution

| Change | Edit | Review |
| --- | --- | --- |
| New component, corrected count or layout | `hardware/components.json` | Manufacturer specification or documented layout, kit contents, exact variant |
| Additional search name | Component `aliases` or `hardware/profiles.json` → `native_models[].aliases` | Confirm the name belongs to one model, keeping every revision distinguishable |
| New native USB revision | `hardware/native.json` and the model in `hardware/profiles.json` | Review the driver, lighting ownership, fan ports, HID matching and both installer paths |
| New test or regression | `hardware/evidence.json` | Exact hardware, platform, versions, steps, observations and a public source |
| Suggested test or owner observation | `hardware/pilot/` and the offline reporting tools | Get the owner’s consent. Keep raw reports private. Review evidence before editing the catalog |

The Rust loaders in `hardware/build/` reject unknown fields, duplicate identifiers, ambiguous names, invalid source links and unsupported protocol versions during a build. They read local JSON. No account, network access or connected controller is needed once Cargo dependencies are cached. The data format provides no packet or script execution facility.

## Describe the attached lights

Each component has a `model`, an array of `aliases`, a count of `leds` per physical unit from 1 through 512, a `shape` of `ring` or `strip`, a `wiring` hint, a possible `controller` USB pair or `null`, and an HTTPS `source`. A named controller must have a native lighting path or an explicit entry in `profiles.json` under `external_controllers`. A kit suggestion is never a hardware match.

Use `series` for one ordered signal that passes through successive components, `mirror` when each branch repeats that signal, and `unknown` when the product specification cannot establish the wiring. Three 16-LED fans require 48 signal positions in series or 16 when mirrored. The actual wiring and channel limit still need confirmation.

The initial profile ID uses the model's lowercase ASCII words joined with hyphens, for example `corsair-ll120-rgb`. On a model rename, keep the previous identifier in the optional `id` field so saved layouts keep resolving. Use exact IDs for saved selections. Aliases help people find a part and never reassign an existing layout.

Only add a `layout` when a source establishes the actual LED order and positions. Leave it absent for an illustrative ring or strip. `coordinates` contains one unique `[x,y]` pair per LED, in thousandths of width and height from the top left. Each integer ranges from 0 to 1000. `order` is a permutation of zero-based point indices in wire order. A two-LED example with reversed signal direction would use the following structure. Replace the example source with the real reference.

```json
{
  "order": [1, 0],
  "coordinates": [[0, 500], [1000, 500]],
  "source": "https://example.org/layout"
}
```

The editor and spatial renderer use the same verified map. Each position in the wire order samples that coordinate in the current layout. Series chains repeat it at successive positions. Mirrored outputs present one independently addressable copy to effects. Dragging, rotating or reversing a zone preserves the selected profile. When the verified map is absent, the illustration is a generic ring or strip.

## Review a native revision

Use uppercase four-digit hexadecimal fields in `VID:PID`. Check the exact vendor, product, HID interface and firmware against the driver. USB IDs, product strings and detector names may each be shared. The `family` and `protocol_version` select the reviewed Airglow implementation contract. Version 1 accepts only `aura` or `nzxt`. A change in the wire protocol requires driver review and tests. The number does not describe the firmware or OpenRGB SDK version.

The native table records numbered lighting channels in `rgb` and speed ports in `pwm`. NZXT ports share a target and report RPM separately. ASUS Aura has three numbered ARGB outputs. A live controller can also expose one fixed [onboard lighting zone](LIGHTING_CHANNELS.md#asus-aura-onboard-lights). The USB row alone cannot establish that the board has these lights.

On active opens of ASUS `0B05` [motherboard controllers](https://github.com/CalcProgrammer1/OpenRGB/blob/a162efbd79b7cf56871ff06a8508844921ed0bf5/Controllers/AsusAuraUSBController/AsusAuraUSBController/AsusAuraUSBControllerDetect.cpp) `18F3`, `1939`, `19AF`, `1AA6` and `1BED`, Airglow requests the [configuration table](https://github.com/CalcProgrammer1/OpenRGB/blob/a162efbd79b7cf56871ff06a8508844921ed0bf5/Controllers/AsusAuraUSBController/AsusAuraUSBController/AsusAuraUSBController.cpp) with `EC B0`. A full `EC 30` reply carries 60 table bytes starting at byte 4. The [fixed bank](https://github.com/CalcProgrammer1/OpenRGB/blob/a162efbd79b7cf56871ff06a8508844921ed0bf5/Controllers/AsusAuraUSBController/AsusAuraUSBController/AsusAuraMainboardController.cpp) uses Direct device `04`. The ARGB headers keep devices `00`, `01` and `02`. Only the leading onboard positions are sent. Airglow subtracts the [trailing non-addressable RGB headers](https://github.com/CalcProgrammer1/OpenRGB/blob/a162efbd79b7cf56871ff06a8508844921ed0bf5/Controllers/AsusAuraUSBController/AsusAuraUSBController/RGBController_AsusAuraUSB.cpp) at table offset `1D` from the fixed count at `1B`. The fixed bank must fit in one 20-position report.

For one matching controller on the exact `TUF GAMING Z890-PLUS WIFI`, Airglow uses [one logical lighting position](https://github.com/hyperb1iss/hypercolor/blob/5955f0ffc52f63603310c6dac4a53b293ed57a33/docs/specs/24-asus-aura-protocol-driver.md#22-board-specific-zone-overrides) when a valid table reports a nonempty fixed bank and [three ARGB headers](https://www.asus.com/motherboards-components/motherboards/tuf-gaming/tuf-gaming-z890-plus-wifi/techspec/). The board name is read locally and stays out of reports. The runtime channel count includes this optional zone. [Issue 22](https://github.com/Heavenlystorm/airglow/issues/22) documents the original limitation in 4.0.2. The new path has simulated coverage and still needs a physical test.

The setup helper generates its detector exclusions from the exact OpenRGB spellings in `native_models[].detectors`. On Windows the mixed NZXT RGB & Fan Controller detector stays enabled. Linux’s pinned bridge splits out `1E71:2011`, `1E71:2019` and `1E71:201F` so their six-channel lighting detector stays enabled while Airglow handles the fan ports. These revisions have zero **native** lighting channels. `1E71:2020` has six. Preserve the separate registration check in `installer/linux/prepare-bridge.py`.

The Linux installer obtains numeric pairs from `--print-native-usb-ids`. The output contains only compiled native IDs and does not enumerate hardware. Never add a vendor wildcard or general bus permission as part of a catalog change.

## Record the evidence

`profiles.json` and `evidence.json` each use `schema_version` 1. Add a row to `evidence.json` → `tests` with a unique, stable lowercase `id`. Record failures and partial results, including the test that exposed them. Keep earlier records when adding a retest.

| Field | What to record |
| --- | --- |
| `kind` | Use `physical` for a new hardware test. Use `historical` for a published observation whose metadata is incomplete. Describe gaps in `limitations`. |
| `hardware_id`, `model` | Exact USB `VID:PID` or PCI `VEN:DEV:SUBVEN:SUBDEV`, plus the exact model and edition. A missing historical ID stays `null`. Native records require the exact matching USB pair and model. |
| `connection`, `usb_interface`, `revision`, `firmware` | Choose `usb_hid`, `usb`, `wireless_receiver`, `bluetooth`, `pci`, or `unknown` for incomplete history. Native uses `usb_hid`. Give the USB interface number if available. Use `null` for unknown revision, firmware or interface. |
| `platform`, `os_version`, `app_version` | `windows` or `linux`, full OS release/build and Airglow version, such as `3.4.1`. |
| `backend`, `backend_version` | `native` and the app build containing the driver, or `openrgb` and the server version actually used. |
| `date`, `steps`, `source` | Test date in `YYYY-MM-DD`, ordered steps as a string array and an HTTPS link to the public result. Redact identifying details first. |
| `results` | Set each measured feature separately. Omitted entries stay `untested`. |
| `zones_tested`, `fan_target` | For working or partial zone tests, give the number exercised. For working or partial fan control, specify `shared` or `independent`. Record RPM separately. |
| `limitations` | Array of concrete observations, missing fields and restrictions. Required for historical, failed and partial tests. |

Valid result fields are `detection`, `static_color`, `live_effects`, `zones`, `rpm`, `fan_control`, `sensors`, `lcd`, `wake`, `reconnect` and `restore`. Use `works`, `partial`, `failed`, `untested`, `requested` or `not_applicable`. Each record needs a measured outcome. A request to change a setting cannot establish that the lights moved or the fan reached the target.

A native `tested` label requires documented detection on the same USB revision, backend and platform. `experimental` identifies a driver awaiting field testing. `unverified` captures an unresolved platform result. None of these labels transfer an individual test to a different operating system, firmware, USB interface or board edition. Historical observations remain outside the pilot’s physical test totals.

Never submit usernames, serial numbers, device paths, network addresses, private logs, credentials or other identifying details. Use a public reference approved by the owner.

## Verify the change

Run the focused checks from the workspace root with Cargo dependencies cached.

```powershell
$env:AIRGLOW_NO_HARDWARE = "1"
cargo test --locked --offline -p airglow-core --lib catalog::tests
cargo test --locked --offline -p airglow-core --lib devices::installer_product_catalog
cargo test --locked --offline -p airglow-setup --lib openrgb::tests
```

On Linux set `export AIRGLOW_NO_HARDWARE=1` before the same Cargo commands. The Windows and Linux CI jobs both run the workspace tests. The mixed-family tests exercise both detector policies on either build host. The installer tests separately exercise the target platform’s actual generated settings.

The website imports `native.json` and `components.json` from the hardware directory of a reviewed **release**. Keep the published snapshot pinned until that release exists. The app builds from its own repository and never depends on a local website checkout.
