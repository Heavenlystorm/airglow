# Kraken X3 sensor readings

Open **Devices** to see pump speed and coolant temperature from an existing local sensor service. Airglow shows the USB product ID so an owner can distinguish the two X3 revisions. A missing value stays unavailable. Zero RPM is shown as zero. Check the cooler and its power using the manufacturer's instructions if the pump appears stopped.

This readout covers the X53, X63 and X73 family. The controller ID alone cannot distinguish the radiator size. These results have been checked with software fixtures. Physical results for each platform and revision are still needed.

| USB ID | Source on Windows | Source on Linux |
| --- | --- | --- |
| `1E71:2007` | Local LibreHardwareMonitor, original X3 controller | Kernel `nzxt_kraken3`, hardware monitoring name `x53` |
| `1E71:2014` | Local LibreHardwareMonitor, later X3 controller | Kernel `nzxt_kraken3`, hardware monitoring name `x53` |

### What Airglow reads

- The Windows helper already supplies a sensor snapshot. Airglow matches structured USB identifiers from [LibreHardwareMonitor 0.9.6](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/blob/v0.9.6/LibreHardwareMonitorLib/Hardware/Identifier.cs) and the [NZXT controller group](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/blob/v0.9.6/LibreHardwareMonitorLib/Hardware/Controller/Nzxt/NzxtGroup.cs). [KrakenV3](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/blob/v0.9.6/LibreHardwareMonitorLib/Hardware/Controller/Nzxt/KrakenV3.cs) reports the pump on fan 0 and coolant on temperature 0. An unrecognized HID path, remote endpoint or product name alone cannot identify the cooler.
- A local Linux sensor snapshot can supply the same readings. The [kernel driver](https://github.com/torvalds/linux/blob/master/drivers/hwmon/nzxt-kraken3.c) names both X3 revisions `x53`. Airglow checks the physical USB HID identity and uses [fan1_input and temp1_input](https://docs.kernel.org/hwmon/nzxt-kraken3.html) from the same directory. It ignores control files and readings marked faulty. Unplugging a device or losing a snapshot removes its readout.
- Private device keys keep the two measurements together. Duplicate channel identities are excluded. The summary contains only the product ID, source and available values. A hardware report is optional and excludes the private keys and live values.

### Ownership and test boundaries

The new display reads already collected sensor data. It does not open USB, launch another controller, issue pump commands or change a fan curve. Existing manual settings remain separate. A working RGB zone in OpenRGB cannot verify a cooling function.

[liquidctl's X3 guide](https://github.com/liquidctl/liquidctl/blob/v1.16.0/docs/kraken-x3-z3-guide.md) and [implementation](https://github.com/liquidctl/liquidctl/blob/v1.16.0/liquidctl/driver/kraken3.py) confirm these measurements. The tool can access the USB interface directly when the kernel is unavailable. Airglow therefore uses it as a reference and does not start a parallel polling process. Running another monitoring utility could interfere with the current owner.

Test the built-in projection offline with `cargo test --locked -p airglow-core --lib kraken`. The tests cover the two product IDs, a different family, two units, sensor faults, disconnection, cached and remote samples, unit conversion and preservation of the existing control state. For a physical check, follow the [hardware test guide](HARDWARE_TESTS.md). Use a known safe cooling plan, compare with the current owner's readings and log the exact USB ID and platform separately.
