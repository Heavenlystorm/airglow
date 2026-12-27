# Report a hardware result

A report can be as small as one missing device or one effect that goes dark after waking. Positive, partial and failed results are all useful. Describe what you have already observed. The report screen reads a snapshot and cannot start a test, change a channel or take over cooling.

## Create and review a report

1. Open **Devices → Hardware report** in a build that includes this feature. Use the normal app with demo mode off. Preview and demo data are excluded. If your build lacks the button, use the [manual checklist below](#what-to-record).
2. Select the relevant devices. Every checkbox starts clear. A controller serving lighting through OpenRGB and fan readings through native USB may have two entries. Use each entry for its own functions. Numbers beside entries apply only to this draft.
3. For an undetected controller, use **Missing a device?** Enter just the product ID and choose **Add**. This marks detection as **Failed**. Add the exact board subsystem for a PCI card.
4. Choose **Edit** beside a selected device to record its outcomes. Use **Requested** for something you want but have yet to test. Leave other functions **Untested**. For wake and reconnect you can enter whole seconds to recover, or seconds waited before declaring failure. Leave the time blank if unknown.
5. Choose **Review report** to see the exact JSON. **Edit results** returns to the choices. **Copy report** puts the reviewed text on the system clipboard. Closing the draft clears the choices. Airglow does not upload the report or file an issue.
6. If you want to share, check the paste again before posting. The [hardware discussion](https://github.com/Heavenlystorm/airglow/discussions/18) and the [hardware issue form](https://github.com/Heavenlystorm/airglow/issues/new?template=hardware-report.yml) are public. Use the form for a repeatable problem or request. Include the date and steps separately. Keep the report private if you are uncomfortable sharing any field.

**Privacy.** Clipboard history, sync and other programs may retain copied text. A rare hardware combination can identify a setup even without a serial number. Select only the entries needed. Never attach a raw inventory, system log, USB tree, screenshot of a device path, credentials or private link.

Airglow exports product IDs and matching catalog labels where available, platform and numeric OS version, app and known managed backend versions, a few capabilities and your choices. A blank model or version stays unknown. The SDK protocol number is separate from the server version. Arbitrary names, serials, persistent device keys, user profiles, filesystem paths, network addresses and device error text are excluded. Remote SDK inventories and remote sensor services are omitted. An advertised mode or an accessible device alone cannot establish that a feature works.

**Kraken X3.** A local sensor provider can identify a `1E71:2007` or `1E71:2014` cooler. Each matched unit gets a separate, unchecked row. You can report detection and whether the pump RPM and coolant temperature readings worked. Live values, control settings and the unit’s private identifier stay out of the report. Report lighting through the lighting entry separately.

### Experimental USB controllers

[USB controller entries](USB_EXPANSION.md) share the USB vendor and product ID and the checks you choose. Live values, colours, serial numbers, device paths and daemon identifiers stay out of these entries. Mark detection separately from the result of an actual lighting or sensor check. A compatible ID or a successful USB transfer alone cannot confirm the lights changed. Leave untested capabilities open. If a separate OpenRGB entry exists, report its results on that entry.

## What to record

Use one platform, build and test date per report. You can also use this checklist without the app.

| Detail | Include |
| --- | --- |
| Test environment | Calendar date, Windows release and build or Linux distribution and version, Airglow version and backend with its version if known. Identify a managed or external server. |
| Device | Exact model, edition, revision, firmware if known, connection mode and USB interface number if applicable. Give the controller separately from lamps, strips or fans. |
| Product ID | USB `VID:PID` or PCI `VEN:DEV:SUBVEN:SUBDEV` in hexadecimal. Shared pairs need the exact product, firmware and interface. A GPU chip name alone leaves the board unknown. |
| Lighting | Detectability, solid colours, visible motion, zone count exercised, first and last lit positions, order, and any unlit channel. Give component count, per-component LED count and sequential or mirrored wiring. |
| Cooling and sensors | State which backend supplies readings. Record RPM, actual speed control, shared or independent targets, temperature readings and LCD behaviour individually. Keep GPU and pump ownership separate. |
| Recovery | What happened after wake, reconnect and exit during normal use. Distinguish automatic recovery, a rescan, restarting software and a failure after waiting. |
| Reproduction | Ordered steps, expected result, observed result, attempts, limitations and whether the same hardware is available for follow-up. Say which functions you only want to request. |

**Windows.** In Device Manager, use the device's **Properties → Details → Hardware Ids**. From `VID_1E71&PID_2022` share only `1E71:2022`. A Windows PCI string `VEN_10DE&DEV_2786&SUBSYS_40E61458` becomes `10DE:2786:1458:40E6`. The last four digits of `SUBSYS` are the subsystem vendor. Leave out device instance paths.

**Linux.** If the tools are already available, read the product pair beside **ID** in `lsusb`. For PCI, use `lspci -nnv` and take the device and subsystem pairs for the same board. Transcribe just the pairs in that order. Describe a permission issue in words. Keep permissions, groups and services unchanged for a report.

An LED count describes the lighting signal. Three 16-LED fans in sequence use 48 positions. The same three on mirrored outputs repeat 16 positions. Trace the existing speed controller separately. **Leave active cooling alone.** Never disconnect a running fan or pump, stop its controller, change a curve or force a failure to fill in this form. A blank result is useful.

## From observation to a physical test

In the source repository, `hardware/pilot/pilot-matrix.csv` expands the 17 scenarios in `hardware/pilot/scenarios.json` across Windows and Linux. Every slot starts **Unrun**, including earlier reference hardware. **Recorded** means that a maintainer linked a reviewed physical test. Check each outcome and the cited source to see what happened.

1. Choose one exact scenario and platform. Check the revision and connection. Preserve an unknown value where the catalog allows it. A kit suggestion, USB match, source registration, Preview session or virtual display cannot verify hardware.
2. On an available test rig, record the installed versions and which process owns each output. Observe the individual functions in the checklist. Keep failures, partial results and previous runs. For a cooling change, use a separate controlled engineering test with a verified fallback and independent monitoring. Cover RPM response, missing inputs, lost acknowledgements, suspend, helper failure, restart and return of control before considering a write path.
3. With the owner's agreement, publish only reviewed, reproducible observations. Follow the [catalog evidence rules](HARDWARE_CATALOG.md#record-the-evidence) to add a `physical` record with an exact platform, model, date, steps and public source. A report, even after manual review, stays unverified until there is separate evidence.
4. Link the record ID in `hardware/pilot/runs.json` only for the matching pilot slot. Resolve the product, firmware and USB interface for `0416:C345` first. Review any upstream warning on held hardware before changing its status. A result for one platform, revision or backend carries no claim for another.
5. Regenerate the matrix using the command below and review the diff. A physical test can record a failure. The matrix lists linked tests in the same order in every column, separated by ` | `. A retest preserves the earlier outcome.

## Review reports offline

Run the following from the repository root with Python 3.10 or later. On Linux use `python3`. The standard library CLI has no network or publication step. Save the reviewed JSON alone in a private local file. The examples below use `owner.json` as a placeholder.

```sh
python -B tools/hardware/report.py validate owner.json
python -B tools/hardware/report.py import owner.json --owner 17 --build 2 --tested-on 2026-12-01 --reviewed --consent
python -B tools/hardware/report.py summary --quarter 2026-Q4
python -B tools/hardware/report.py matrix
```

- **Validate** checks UTF-8 JSON, schema, permitted field names and values, catalog labels, counts and timings. It rejects duplicate keys, Preview data and files over 512 KiB. It neither prints nor archives the payload. `tools/hardware/fixture.json` is a synthetic validation sample with version `0.0.0`. Import rejects it.
- **Import** requires explicit owner consent and a human check for privacy, plausible dates, platform, version, backend and identity. Reject synthetic observations and remove private details before running it. Use a stable, locally assigned numeric owner code, a machine number within that owner, and the actual test day. Never use an account ID, serial, IP address or hashed device key. The optional `--rig-available` flag requires a specific follow-up offer. Keep the same numbers on retests. Exact repeats for that owner, build, day and normalized JSON are ignored.
- **Storage** defaults to `target/hardware-review/reports.sqlite3`. This private, unencrypted archive is inside build output and can disappear during cleanup. For ongoing review, pass the same `--archive` path on `import` and `summary` in an access-controlled folder outside the repository. Never distribute the database, raw input or a correspondence table. Use only a local archive you created.
- **Summary** reads the archive without changing it. An absent archive contributes zero owner observations. The default period is the current calendar quarter through today in UTC. A past quarter ends on its last day. The output separates physical records, voluntary owner reports, pilot priorities and requests outside the pilot.
- **Matrix** writes UTF-8 CSV on standard output and reads no owner records. Use `python -B tools/hardware/report.py matrix --write` to regenerate the checked-in CSV.

### How to interpret a quarter

| Measure | Counting rule |
| --- | --- |
| Physical coverage | One scope per platform, product ID, model, revision, firmware, connection, interface, OS build, Airglow version and backend/version. Historical entries stay outside verified totals. The report lists each dated test and its source. |
| Verified live effects | Among scopes with a measured live effect, every measured live result in that scope must work. Detection and mode advertisements cannot qualify. |
| Usable fan control | Among scopes with a fan-control observation, at least one test must show the target type, successful fan control, RPM and handoff together. Any contrary measured fan, RPM or handoff result blocks a pass for that scope. |
| Reconnect failures | Physical counts use scopes with measured reconnects and include any failure. The separate owner ratio uses measured owner results. Partial recoveries are listed separately. |
| Unverified demand | One outcome per owner, OS, ID, reported model, backend and function. Failure takes precedence over partial, then working and requested. An unresolved request for one of two identical units stays open even if the other works. Unknown IDs can group different products. Exclude them from model-specific claims. |
| All requested functions work | Each owner, machine number and platform with an explicit request or observation counts once. A working observation can resolve an earlier request for the same device, backend and function on that build. An unresolved request, partial result or failure prevents success. Omitted, untested and inapplicable functions are excluded. |

Wake and reconnect timings show the sample size, median and longest time per outcome. For each owner the summary uses the longest reported time for their worst outcome. Failed attempts measure the time waited and stay separate from recovery times.

Publish counts with their denominator, period, unverified requests and age. Age is measured in days through the end of the selected period. A percentage of `null` means there were no eligible observations. Self-selected reports describe the submitted sample. They cannot establish general coverage. Inspect rows for conflicts and avoid sharing small combinations that reveal a particular owner.

The pilot order considers distinct requesting owners, physical and owner problems, available rigs, related requested IDs, pilot group and risk. Held cases stay last. Treat shared protocol work as a lead to investigate. The order never approves a driver, makes a supported-device claim or commits to a release. See the drafts in `hardware/pilot/OUTREACH.md` when a test needs another owner or manufacturer.

## Check the tools without hardware

Set `AIRGLOW_NO_HARDWARE=1` in the process environment first. In PowerShell use `$env:AIRGLOW_NO_HARDWARE = "1"`. On Linux use `export AIRGLOW_NO_HARDWARE=1`. The Rust commands use cached dependencies.

```sh
python -B -m unittest discover -s tools/hardware -p "test_*.py"
python -B tools/hardware/report.py validate tools/hardware/fixture.json
cargo test --locked --offline -p airglow-core --lib hardware_report
cargo test --locked --offline -p airglow-ui --lib report_ui
```
