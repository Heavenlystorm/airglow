# Glorious Model O- Wireless battery

Use the **Model O- Wireless receiver** with the mouse awake. Close Glorious CORE and other mouse or battery tools first. Request one reading. The returned percentage is what the receiver reported. It can be out of date. The receiver can go to sleep while the mouse is plugged in, even if a different utility continues showing the last percentage.

Airglow accepts only the 2.4 GHz receiver `258A:2024`. The minus sign in the model name matters. The USB cable `2013`, Model O `2022`, Model D- `2014` and `2025`, and the generic `2026` dongle are excluded. There is no lighting, profile, DPI, charging state or input control on this route.

## Required identity

* USB release `0100`, manufacturer `Glorious`, product `Model O- Wireless`.
* Interface 2, vendor page `FFFF`, usage `0000`. Interface 1 also exposes the vendor page, alongside keyboard functions.
* A single top-level application collection containing exactly one unnumbered 64-byte feature report. Reject any input, output, numbered or additional reports and any mismatch between discovery and the opened descriptor.

The [owner's USB headers and tests](http://tingo.homedns.org/gadgets/glorious_model_o_minus_wireless) show the receiver and cable separately. The configuration header records a 20-byte HID report descriptor and a 64-byte interrupt IN endpoint. It does **not** give the report descriptor body. An endpoint alone cannot establish the HID report types. The [Windows owner's results and diagnostics](https://github.com/HeyOkay/HaloBattery/issues/221#issuecomment-6875636035) identify interface 2, usage `FFFF:0000` and a 65-byte feature buffer. The fixture is a synthetic 20-byte example. A device with a different layout stays unavailable. Airglow does not use a length-only match.

## One status exchange

Send one `SET_FEATURE` with the hidapi prefix and payload starting `00 00 00 02 02 00 83`, padded with zeros through byte 64. Wait 100 ms and make a single `GET_FEATURE` for report zero on the same handle. Require exactly 65 bytes including the leading zero. No pre-read, retry, polling or fallback to another collection.

The [mxw device table](https://github.com/korkje/mxw/blob/5b517db12b48dcbeaac9588dea73797c12bdf02b/src/util/devices.rs#L69-L111) identifies the receiver. Its [battery exchange](https://github.com/korkje/mxw/blob/5b517db12b48dcbeaac9588dea73797c12bdf02b/src/report/battery.rs#L5-L34) uses the same feature request. The 100 ms delay and awake status follow [HaloBattery's receiver implementation](https://github.com/HeyOkay/HaloBattery/blob/37906400873bf66ad55c1ea69ebc307a92e8f67c/providers/glorious.py#L52-L102). Only the captured awake prefix `00 A1 00 02 02 00 83 00` and a charge byte at offset 8 from 1 through 100 are accepted. Treat zero as unavailable. Ignore the remaining bytes. The device has no transaction ID in this exchange. A matching reply cannot prove when the mouse last measured its charge.

| Public example | Result |
|---|---|
| Awake receiver, prefix `00 A1 00 02 02 00 83 00 26` | Reported battery 38% |
| Cable attached, receiver prefix `00 A4 00 02 02 00 83 00 00` | Unavailable |
| Echo, waking status, unrelated or incomplete reply | Unavailable |

Both prefixes come from the [same owner report](https://github.com/HeyOkay/HaloBattery/issues/221#issuecomment-6875636035). The other utility can [reuse a previous reading when the cable is present](https://github.com/HeyOkay/HaloBattery/blob/37906400873bf66ad55c1ea69ebc307a92e8f67c/providers/glorious.py#L180-L201). Airglow does not infer a cable measurement or substitute a previous value.

## Platform checks

The [Windows hidapi feature path](https://github.com/libusb/hidapi/blob/hidapi-0.15.0/windows/hid.c#L1300-L1358) counts the zero prefix for unnumbered reports. The [Linux hidraw parser](https://github.com/libusb/hidapi/blob/hidapi-0.15.0/linux/hid.c#L345-L410) recognizes an explicit zero usage. The [USB HID driver](https://github.com/torvalds/linux/blob/v6.18/drivers/hid/usbhid/hid-core.c#L869-L906) preserves byte zero and counts it on a successful read. Reject unexpected lengths without shifting bytes.

Airglow's tests use synthetic descriptor items and padded public status prefixes. Physical Windows and Linux verification is still needed. For an owner report, include the USB pair, release, OS, connection, whether the mouse was awake and the displayed result. Compare with another tool in a separate session. Omit serials, system paths, raw diagnostics and input events.
