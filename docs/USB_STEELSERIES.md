# SteelSeries Rival 3 Gen 2 wired lighting

The optional static color route targets only `1038:1870`. It is based on public hardware tests and offline Airglow fixtures. Airglow still needs physical verification on Windows and Linux.

## What changes

The three sections are the top, middle and bottom of the strip, in that order. There is no separate logo zone. Select only the sections you want to change. Each selected section gets one solid RGB color. This replaces any rainbow effect on that section. Brightness stays at its current setting, so a mouse set to zero brightness can remain dark.

The tested mouse keeps these changes in RAM. Closing Airglow does not restore the previous color. Unplugging and reconnecting the mouse reloads its saved settings. Close SteelSeries GG, Engine and other mouse or RGB tools before applying a color. Another program's later save can store **all** live settings, including the color. Reconnect before using another tool if you want to discard the change.

An acknowledgement means the mouse recognized the command. The device does not report its visible color back. A missing reply can occur after a partial change. Check the strip before trying again.

## Device and report checks

- Require the exact wired USB pair, device revision `1.01`, manufacturer `SteelSeries` and product `SteelSeries Rival 3 Gen 2`. Wireless or first-generation models and Prime are excluded.
- The configuration interface is `3`, vendor page `FFC0`. The [published descriptor analysis](https://github.com/szymonwilczek/alloyctl/blob/d43387e8201b93513dbb3752f2a67b93b74a4c53/Documentation/protocol/steelseries-rival3-gen2.rst#L8-L58) omits its local usage number. Require a nonzero usage identical in enumeration and the single application collection on the open handle. Reject input interfaces and the separate `FF00` event collection. The [Linux Hardware inventory](https://linux-hardware.org/?id=usb:1038-1870) and a [Rivalcfg owner report](https://github.com/flozz/rivalcfg/issues/249) corroborate product identity.
- Require one unnumbered report per direction with 64 bytes of input, 64 of output and 514 of feature payload. The hidapi length convention adds a leading zero to writes and features, giving lengths 65 and 515. The feature size is a descriptor check only. No feature request is sent.
- The only output is `00 21 mask`, three fixed RGB triplets and zero padding to 65 bytes. Use masks `01`, `02` or `04` individually, leaving the other triplets zero. Require a 64-byte input beginning with `21` followed by zeros after each command. A reply contains no zone or sequence number, so never pipeline packets or retry automatically.
- Leave at least 50 ms between zones and discard pending replies before each command. This matches the [Rivalcfg delay and warning](https://github.com/flozz/rivalcfg/blob/189ff05f4022d58b9bac5cf388ad4a4b4892fc7f/rivalcfg/mouse.py#L85-L101) and the [separate Linux implementation](https://github.com/Ven0m0/steelseriesgg-rs/blob/7805ec17f911b06b0678297fd59865fbbf68b896/docs/development/devices.md#L219-L231). The minimum safe interval for this exact mouse has not been established.
- No brightness, effect, save, profile, button, polling rate or sensitivity commands. In particular `11 00` commits the global configuration and must never be appended. A change to this path requires rechecking that no save command can reach the transport.

The [measured zone behavior](https://github.com/szymonwilczek/alloyctl/blob/d43387e8201b93513dbb3752f2a67b93b74a4c53/Documentation/protocol/steelseries-rival3-gen2.rst#L106-L129) and [power-cycle test](https://github.com/szymonwilczek/alloyctl/blob/d43387e8201b93513dbb3752f2a67b93b74a4c53/Documentation/protocol/steelseries-rival3-gen2.rst#L222-L232) agree with the separate color and save commands in the [Rivalcfg profile](https://github.com/flozz/rivalcfg/blob/189ff05f4022d58b9bac5cf388ad4a4b4892fc7f/rivalcfg/devices/rival3_gen2.py) and [per-zone fixtures](https://github.com/flozz/rivalcfg/blob/189ff05f4022d58b9bac5cf388ad4a4b4892fc7f/test/devices/old_specs/test_rival3_gen2.py#L56-L92).

A second [Linux hardware test on firmware 1.1.6](https://github.com/Ven0m0/steelseriesgg-rs/blob/7805ec17f911b06b0678297fd59865fbbf68b896/docs/development/devices.md#L275-L311) confirmed per-zone color and restoration of the original rainbow lighting after reconnect. The existing click effect remained visible. A previous report of a zone changing its neighbors lacked packet details. Test one section at a time and stop if a neighboring section changes.

## Verification still needed

The offline descriptor is synthetic and encodes the documented report lengths. The first owner check should confirm the exact application usage, feature payload size, USB strings and revision before applying a color. If any check fails, keep the interface unavailable and collect only redacted descriptor metadata. Avoid input event recordings and serial numbers. With a matching device and explicit consent, try the middle section first, confirm its neighbors and mouse behavior are unchanged, then verify the saved colors return after a reconnect with other lighting software closed.
