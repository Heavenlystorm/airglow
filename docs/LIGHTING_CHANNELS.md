# Set up connected lights

Open **Devices → Set up LEDs**. On a sample PC, choose **Try LED setup** to use an isolated layout. The [hardware finder](https://airglowrgb.com/supported-hardware/#finder) can help identify the controller and the lights attached to it.

Identical controllers have a number in the current list. It can change after reconnection. Match the physical output again before confirming. You can also open **LEDs**, **Set up** or **Steps** on a specific controller. **Geometry** keeps position, angle and direction available after saving a component. Use **Edit LEDs** for the part or count.

### ASUS Aura onboard lights

On supported motherboards, **Devices → Set up LEDs → Onboard LEDs** controls the lights built into the board. Select **Add to layout → Add output** to include them in your scene. Your three ARGB header assignments stay in place. A background scan leaves the new zone out until you add it. **Rediscover zones** can also bring back other omitted outputs.

Turn lighting on and choose **Check lights · 6 s**. For one color position, look for a change from green to blue on the motherboard. Several physical LEDs can share that color. Check that the ARGB headers keep their own colors. **Leave this output unused** removes just the onboard zone and its overrides.

If the option is missing, choose **Rescan**. Airglow keeps the existing headers available when the controller cannot confirm an onboard layout. Increasing an ARGB strip length cannot reach these lights. For a [hardware report](HARDWARE_TESTS.md), include the exact board model, the Aura USB product ID and what you observed on the board and headers separately.

### Trace the cables

The controller sends colors. A fan's speed cable might go to the motherboard or another hub. A successful lighting check says nothing about fan control. Check the exact connector type, voltage, power limits and LED count in the controller and part manuals before proceeding.

1. Select the physical channel. Compare its name and USB ID with the hardware. A controller can report zero LEDs even when it is connected.
2. Select **Choose part** and search for a model or part number. Alternatively choose a custom fan or strip and enter its addressable position count. One position takes a single color and can control several physical LEDs. Enter how many parts are connected. Compare the part specifications with the controller’s actual channel limit. For example, the [Riing Trio 20 has 60 positions](COMPONENT_SOURCES.md) but its OpenRGB 1.1 driver permits only 54 per zone.
3. Pick **In series** if each part passes the signal to the next. Three 12-LED fans then use 36 positions. Pick **Mirrored** if a splitter repeats the same signal. The same three fans then use 12 positions. Check the wiring before choosing. The diagram shows signal order and does not promise an exact physical LED map.
4. If the LED count must change, follow the service instructions below. If a previously omitted output is available, choose **Add to layout** and confirm. Adding it can start the active scene.
5. Turn on the zone and check its first and last LEDs with **Check lights**. Green marks the first position and blue marks the last. A white point travels between them where space permits. A single position changes from green to blue. Check the channel, color order and direction. The scene returns after six seconds or when you choose **Stop check**.
6. Choose **Review layout** and **Save layout** after confirming that the diagram matches your wiring. This saves the local layout. The color check alone saves nothing.

### Which service owns the channel?

| Display | Action |
| --- | --- |
| Native USB | Check the physical count. The initial local strip is an estimate. Saving changes the layout used by Airglow. Existing saved layouts are preserved. |
| Bundled OpenRGB profile | For a recognized adjustable output, choose **Review LED count** and confirm the exact old and new values. The SDK pauses lighting briefly while it applies the change and reads the controller back. A separate confirmation saves the Airglow layout. |
| OpenRGB server | Edit the channel length in the zone editor on the server that supplies the lights. Save and choose **Rescan** in Airglow. A second copy of OpenRGB uses its own profile. |
| Lighting paused | Choose **Review**. Restore any removed output and use **Add to layout** for each missing channel with a nonzero count. Check that the selected controller has a single owner before proceeding. |
| Unavailable | Check the reason shown. Matrix maps, firmware-only effects, native ownership, unresolved duplicate identities and fixed empty channels have different limits. Do not start a second writer. |
| Removed or unused | Airglow respects a removed zone or an explicitly configured zero count. Use **Restore output** only for the output you intend to bring back. |

The initial managed sizing policy covers exact reviewed layouts for Lighting Node Pro and Core, Razer Chroma Addressable RGB and the original Nollie 8 and 16 controllers. A matching name or vendor alone is insufficient. See the [protocol checks and limits](OPENRGB_ZONE_PROTOCOL.md). These are software-tested operations. No physical pilot result should be inferred.

If an older full installation cannot [prove ownership of its private profile](BRIDGE_OWNERSHIP.md), the server stays under external management. Use a matching full installer or configure your own server. Airglow does not elevate itself, commandeer a second process or change a server merely because it listens on the usual port.

On these controllers, the driver can update several outputs or commit the entire frame together. Airglow pauses streaming whenever a nonzero channel is missing. This also applies during the six-second check and when turning the lights off for sleep. Temporarily skipping an output can leave the last color visible on the whole controller. If you want one output dark, keep it in the layout and switch the zone off. A channel that reports zero does not need a layout.

### Recovery

- To undo a verified count change, choose **Restore** with the previous count and confirm it. This option lasts only for the connection that verified the change.
- After an error or service restart, choose **Rescan**. Compare the reported count with your saved layout. A timeout can mean the server applied a change but lost the reply. Airglow never sends the count again on its own.
- On native NZXT and ASUS hubs, changing the layout can clear a channel that Airglow previously lit. At sleep or exit, blackout applies only to assigned lighting channels and those still carrying an earlier Airglow frame. A fan connection alone does not give Airglow control of unused lighting headers.
- **Leave this output unused** removes its local zone and overrides and keeps it out of automatic discovery. The controller's count stays unchanged. **Rediscover zones** is a broader reset, so use the individual restore option when possible.
- Older profiles may identify a controller by its model alone. Airglow checks the assignments before adding, removing or resizing a channel. If another output would move, the change is refused. Reconnect any missing controllers, review their identities and keep a local backup before revising the layout.
- For network devices see [Govee LAN and DDP](OPENRGB_NETWORK_LIGHTING.md). For cooling readouts see [Kraken X3](KRAKEN_TELEMETRY.md).
- To report a missing device or a failed feature, choose **Devices → Hardware report**, select the items and review the exact text. **Copy report** puts it on your clipboard. Nothing is uploaded. See [the testing guide](HARDWARE_TESTS.md) for what to include.
