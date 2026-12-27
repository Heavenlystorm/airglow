# HyperX Pulsefire Haste Wireless battery

Airglow can ask the **original Pulsefire Haste Wireless** for its reported charge. Select either the USB cable or the 2.4 GHz receiver and request one reading. Close NGENUITY and other mouse or battery tools first. The Haste 2, its wireless variants and the original wired-only Haste use different identities.

A receiver can reply while the mouse is asleep, and its reading may be old. If the level looks wrong, wake the mouse before requesting another sample. The status command also acts as a heartbeat. Airglow sends it only on request, with no background polling. Missing charge data is shown as unavailable. Airglow makes no estimate from voltage and does not infer a charging state from the selected connection.

## Device checks

| Connection | USB pair | USB release | Descriptor evidence |
|---|---|---|---|
| 2.4 GHz receiver | `03F0:028E` | `41.09` | [Receiver and interface layout](https://github.com/evan-razzaque/open-pulsefire-haste/blob/294f7f0edf6d8f4e1db668d08a85828c452c9f69/protocol/README.md#L123-L257) |
| USB cable | `03F0:048E` | `11.11` | [Cable and interface layout](https://github.com/evan-razzaque/open-pulsefire-haste/blob/294f7f0edf6d8f4e1db668d08a85828c452c9f69/protocol/README.md#L260-L425) |

Both require manufacturer `HP, Inc`, product `HyperX Pulsefire Haste Wireless`, interface 2 and one vendor application collection `FF00:0001`. Require exactly one unnumbered 64-byte input and output and no feature reports. Reject other collections, numbered or mixed reports and unreviewed USB releases. The mouse and keyboard interfaces are excluded.

## One request

Discard queued reports first. Send only `00 51` followed by zeros to a total of 65 bytes. The leading zero is the hidapi prefix for an unnumbered report. Wait up to 800 ms for one new 64-byte reply. Reject a missing, short, oversized or unrelated response. There is no retry or fallback command.

The [documented heartbeat](https://github.com/evan-razzaque/open-pulsefire-haste/blob/294f7f0edf6d8f4e1db668d08a85828c452c9f69/protocol/README.md#L829-L846) starts with `51 00 00 09`. Byte 4, counting from zero, is the device-reported percentage. Accept only 1 through 100. Some firmware returns zero or `FF` for unknown. Require byte 5 to match an observed state. The receiver can report discharge or charging. The cable can report charging or full, with full accepted only at 100%. Ignore all opaque fields.

[BatteryHub's Windows owner test](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/blob/c46ba83205b33097d26b7e22fb43f7fad679c5ec/docs/hyperx_pulsefire_haste.md#L5-L26) observed 100% via cable and receiver. An [independent receiver capture](https://github.com/sktdr-chan/sktdr-mouse/blob/ed0246015a97896772ab905185d724ef69d8d4a8/research/hyperx-pulsefire-haste-wireless.md#L37-L48) shows 84% while charging and documents responses during sleep. The [OpenMouse decoder](https://github.com/OpenMouse-Project/mouse-protocol/blob/6e3eac997b73cca1371e00fd859c6e899f3f9798/src/hyperx/index.ts#L214-L246) also treats zero or an out-of-range value as unknown. These references describe upstream tests. Airglow has offline protocol fixtures, including that published 84% prefix with synthetic padding. Physical Windows and Linux tests are still needed.

## Why controls stay separate

No lighting, button, profile, polling rate or DPI commands are included. One [protocol description](https://github.com/evan-razzaque/open-pulsefire-haste/blob/294f7f0edf6d8f4e1db668d08a85828c452c9f69/protocol/README.md#L474-L487) reports a short-lived LED update. The [other owner's test](https://github.com/sktdr-chan/sktdr-mouse/blob/ed0246015a97896772ab905185d724ef69d8d4a8/research/hyperx-pulsefire-haste-wireless.md#L104-L138) also saved settings and restored the profile. It does not isolate a temporary LED command or its interaction with sleep. Keep the route limited to the single battery request.

For a useful owner report, include the USB pair, release, cable or receiver, whether the mouse was awake and the displayed percentages. Compare with another tool in a separate session. Omit serials, system paths, packet dumps and mouse or keyboard activity.
