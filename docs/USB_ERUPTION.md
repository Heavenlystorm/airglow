# Cached ROCCAT battery on Linux

If Eruption is already managing your device, select the device in Airglow and request a battery reading. Airglow listens for one status broadcast for up to four seconds. It never starts Eruption, opens the peripheral, changes lighting or requests elevated access.

| USB device | Model | Battery steps reported by Eruption |
|---|---|---|
| `1E7D:2D5F` | ROCCAT Kain 200 AIMO | 0, 20, 40, 60, 80, 100% |
| `1E7D:3A37` | ROCCAT Elo 7.1 Air | 0, 25, 50, 75, 100% |

**Cached** means Eruption supplied its last known level. It does not include a measurement time. A change to another device can cause a broadcast of the whole cache. An unchanged level or quiet radio may leave you without a reading, especially with the headset. Try again when device status changes. Missing data never means an empty battery. Only a reported zero with a matching raw battery code and enabled transceiver produces 0%.

Connect one unit of the selected model at a time. Airglow checks the local USB allocation before and after the wait. Rescan after disconnecting or changing devices. Neither the Kain's alternate ID nor a different Elo USB revision is included in this route.

## What Airglow checks

- Connect as an ordinary user to the local Linux system bus only. The system socket must have a root peer. The [Eruption bus policy](https://github.com/eruption-project/eruption/blob/4884ace33ed560ba058e5fa2824b4f3852f0ca90/support/dbus/org.eruption.control.conf#L26-L36) reserves the service for root. Require the same root-owned unique bus name before and after receiving a message. Other bus configurations can leave this feature unavailable.
- Ask the bus broker for the existing owner and register a signal filter. Accept only the public `DeviceStatusChanged` signal at `/org/eruption/devices`, interface `org.eruption.Device`. Airglow sends no method or property requests to Eruption. Its [monitor access checks](https://github.com/eruption-project/eruption/blob/4884ace33ed560ba058e5fa2824b4f3852f0ca90/eruption/src/dbus_interface.rs#L1610-L1658) can trigger a system authentication prompt.
- Read one bounded JSON string. Require exactly one match by USB vendor and product, valid nonduplicated device slots, an enabled transceiver, and consistent model-specific raw and percentage fields. Reject malformed, missing, ambiguous or stale slots and discard all other data. Only the battery label, percentage and unit reach the reading. No serial numbers are requested.

## Evidence and test limits

This route follows Eruption's [device registrations](https://github.com/eruption-project/eruption/blob/4884ace33ed560ba058e5fa2824b4f3852f0ca90/eruption/src/hwdevices/mod.rs#L120-L145), [Kain 200 status decoder](https://github.com/eruption-project/eruption/blob/4884ace33ed560ba058e5fa2824b4f3852f0ca90/eruption/src/hwdevices/roccat_kain_2xx.rs#L490-L545), [Elo 7.1 Air status decoder](https://github.com/eruption-project/eruption/blob/4884ace33ed560ba058e5fa2824b4f3852f0ca90/eruption/src/hwdevices/roccat_elo_71_air.rs#L386-L419), [cache update](https://github.com/eruption-project/eruption/blob/4884ace33ed560ba058e5fa2824b4f3852f0ca90/eruption/src/events.rs#L146-L179), [change detection](https://github.com/eruption-project/eruption/blob/4884ace33ed560ba058e5fa2824b4f3852f0ca90/eruption/src/main.rs#L988-L1015) and [broadcast implementation](https://github.com/eruption-project/eruption/blob/4884ace33ed560ba058e5fa2824b4f3852f0ca90/eruption/src/dbus_interface.rs#L984-L1017). Its [client declaration](https://github.com/eruption-project/eruption/blob/4884ace33ed560ba058e5fa2824b4f3852f0ca90/pyroclasm/src/dbus_client.rs#L1018-L1040) confirms one string in the event.

The Airglow tests use synthetic messages, reference battery scales and a fake changing service owner. They cover invalid messages, duplicate devices, missing updates and service restarts. A live Eruption session and physical hardware still need owner verification. For a useful report, include the USB pair, Eruption version and whether the displayed percentage agrees with Eruption. Omit serials, bus addresses and raw message dumps.
