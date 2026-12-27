# Offline Linux LampArray trial

This checks the OpenRGB route for the Razer Barracuda X Chroma dongle `1532:0574`. It counts **zero physical tests**. The [first owner](https://github.com/openrazer/openrazer/issues/2704#issuecomment-5208996279) supplied the six-lamp attributes, report IDs and sizes. A [second owner](https://github.com/openrazer/openrazer/issues/2704#issuecomment-5813709298) independently reported the same attributes and working Direct mode on Debian. Neither owner tested this Airglow build.

Run from the repository root on Linux with Python 3, a C++17 compiler and an existing copy of `openrgb-8e16de2.tar.gz`. The package argument is optional.

```sh
AIRGLOW_NO_HARDWARE=1 python3 -BI tools/openrgb-trial/lamparray/check.py \
  --data /path/to/archives \
  --linux-deb /path/to/Airglow-Setup-3.5.0-linux-x86_64.deb
```

The trial verifies the source digest and local release pins. It compiles the unchanged [detector](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/HIDLampArrayController/HIDLampArrayControllerDetect.cpp), [controller](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/HIDLampArrayController/HIDLampArrayController.cpp) and [RGB adapter](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/HIDLampArrayController/RGBController_HIDLampArray.cpp). The registration scaffold reuses the original matching logic. Only an in-memory HID transport and thread-free RGB base are available. No HID library, USB enumeration, system settings, network, daemon or installed OpenRGB is needed. The descriptor and positions are synthetic. Owner measurements provide the array attributes and programmable color levels. No serial data is included.

With the published 3.5.0 package, the script verifies both SHA-256 digests, the adapter type and a separate registration initializer in the Linux x86-64 ELF. It never runs the packaged bridge. The byte offsets are specific to this build. A new build needs independent inspection.

## What to expect

* The [generic registration](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/DetectionManager.h#L536) accepts page `0059`, usage `0001` across vendors. Its [default](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/DetectionManager.h#L457) is enabled. Device permissions, another detector or user settings may still prevent discovery.
* Detection gets report `31`, selects lamp zero with `32 00 00`, then gets six `33` reports. The driver requests 65 bytes and the fixture returns 29 per lamp. The adapter requests a serial string and receives none. It exposes one matrix zone, six lamps and type Unknown for headset kind 11. The owner reports mirrored lighting on both cups and unreliable positions.
* Direct mode sends `36 00`. Distinct RGB and black each produce one 51-byte `34` report, IDs 0–5, full intensity and the completion flag. The fixture checks all bytes, including unused zero padding. No `35` range writes occur. The reported minimum interval is 20 ms. This test makes no timing claim about the full application.
* Selecting Autonomous sends `36 01`. Closing Direct without this step produced no restore command. A simulated write failure was ignored by the adapter. A submitted frame cannot confirm a visible change.

## Failure cases

A failed open, unavailable descriptor or explicit zero report ID yields no controller. A missing array reply or zero count also yields no controller, but still triggers the lamp-zero request. A three-byte partial reply containing the count and failed per-lamp reads each leave a six-lamp controller visible. These cases are recorded as upstream limitations.

The [report-ID storage](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/HIDLampArrayController/HIDLampArrayController.h#L127-L131) has no default initialization. The [missing-report check](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/Controllers/HIDLampArrayController/HIDLampArrayController.cpp#L110-L155) can read an uninitialized field if a usage is omitted entirely. The deterministic negative fixture explicitly maps one ID to zero and also tests complete descriptor-read failure. It does not claim arbitrary malformed descriptors are safe.

## Recorded result

The ten simulated cases completed without a crash in an isolated Linux environment. The published 3.5.0 package passed the static checks. AddressSanitizer reported no error. UndefinedBehaviorSanitizer flagged the [upstream empty matrix initialization](https://github.com/CalcProgrammer1/OpenRGB/blob/8e16de27858cf2be6af54a33ce003df74cb9fd3e/RGBController/RGBControllerInterface.h#L270-L289), which passes a null data pointer to a zero-length `memset`. Its strict run stopped there. The recovery run finished with this single diagnostic. The trial leaves Linux access rules and production profiles unchanged.
