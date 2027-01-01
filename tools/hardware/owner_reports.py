"""Strict local validation and review of opt-in Airglow hardware reports.

Only accepted fields enter the review database. Never log the input or include
its content, the source filename or the reviewer's owner number in summaries.
"""

from __future__ import annotations

import json
import re
import sqlite3
from contextlib import closing
from datetime import date, datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HARDWARE = ROOT / "hardware"
PILOT = HARDWARE / "pilot"
ARCHIVE = ROOT / "target" / "hardware-review" / "reports.sqlite3"
MAX_BYTES = 512 * 1024
PLATFORMS = ("windows", "linux")
FEATURES = (
    "detection",
    "static_color",
    "live_effects",
    "zones",
    "rpm",
    "fan_control",
    "sensors",
    "lcd",
    "wake",
    "reconnect",
    "restore",
)
OBSERVED = ("works", "partial", "failed")
OUTCOMES = ("untested", "requested", *OBSERVED, "not_applicable")
MODES = (
    "unknown",
    "direct_available",
    "direct_active",
    "direct_requested",
    "custom_active",
    "custom_requested",
    "no_direct",
)
BASE = {"hardware_id", "model", "backend", "backend_version", "results"}
HID = {"accessible", "rgb_channels", "fan_ports"}
SDK = {"led_count", "zone_count", "empty_zones", "direct_advertised"}
LINK = {"mode", "native_owned", "sdk_protocol"}
VERSION = r"[0-9]{1,5}\.[0-9]{1,5}\.[0-9]{1,5}(?:-(?:alpha|beta|rc)(?:\.[0-9]{1,5})?)?"


class Invalid(ValueError):
    """Review-safe validation error. Do not include untrusted input."""


def require(test, message):
    if not test:
        raise Invalid(message)


def unique_pairs(items):
    result = {}
    for key, value in items:
        require(key not in result, "Duplicate JSON key.")
        result[key] = value
    return result


def decode(raw):
    try:
        # Non-finite JSON numbers are rejected by the closed field types below.
        return json.loads(raw, object_pairs_hook=unique_pairs)
    except Invalid:
        raise
    except (ValueError, RecursionError):
        raise Invalid("Invalid JSON. Paste the complete report without markdown.") from None


def read_json(path, limit=MAX_BYTES):
    require(path.is_file(), "Expected an existing local file.")
    with path.open("rb") as stream:
        raw = stream.read(limit + 1)
    require(len(raw) <= limit, "File exceeds the size limit.")
    try:
        return decode(raw.decode("utf-8-sig"))
    except UnicodeError:
        raise Invalid("Expected a UTF-8 JSON file.") from None


def matches(pattern, value):
    return type(value) is str and re.fullmatch(pattern, value) is not None


def number(value, cap, minimum=0):
    return type(value) is int and minimum <= value <= cap


def review_day():
    """Keep the reporting cutoff consistent on different review machines."""
    return datetime.now(timezone.utc).date()


def valid_id(value):
    if not matches(r"[0-9A-F]{4}:[0-9A-F]{4}(?::[0-9A-F]{4}:[0-9A-F]{4})?", value):
        return False
    return all(v not in {"0000", "FFFF"} for v in value.split(":")[::2])


def iso_day(value):
    require(matches(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", value), "Expected YYYY-MM-DD.")
    try:
        return date.fromisoformat(value)
    except ValueError:
        raise Invalid("Invalid calendar date.") from None


def catalog():
    """Only checked-in names can be accepted, even when a report is edited."""
    native = {item["id"]: item for item in read_json(HARDWARE / "native.json")}
    pilot = read_json(PILOT / "scenarios.json")
    require(
        pilot["schema_version"] == 1 and tuple(pilot["platforms"]) == PLATFORMS,
        "Unsupported pilot schema.",
    )
    scenarios = {}
    for row in pilot["scenarios"]:
        key = row["hardware_id"]
        require(valid_id(key) and key not in scenarios, "Invalid or duplicate pilot identifier.")
        require(
            row["group"] in ("A", "B", "C", "D", "Hold")
            and row["risk"] in ("low", "medium", "high")
            and matches("[a-z0-9-]+", row["family"]),
            "Invalid pilot classification.",
        )
        if key in native:
            require(native[key]["model"] == row["model"], "Pilot and native labels differ.")
        scenarios[key] = row
    return native, scenarios


def check_device(device, app_version, native, scenarios):
    require(type(device) is dict and BASE <= device.keys(), "Incomplete device entry.")
    key, label, backend = device["hardware_id"], device["model"], device["backend"]
    version = device["backend_version"]
    require(key is None or valid_id(key), "Use an uppercase USB pair or complete PCI subsystem ID.")
    require(
        backend in ("native", "openrgb", "libre_hardware_monitor", "hwmon", "unknown"),
        "Unknown backend.",
    )
    allowed = BASE | {"seconds"}
    model = native.get(key, {}).get("model")
    if backend == "native":
        allowed |= HID
        require(HID <= device.keys() and version == app_version, "Invalid native backend fields.")
        require((key is None or key in native) and label == model, "Unknown native model.")
        require(
            type(device["accessible"]) is bool
            and number(device["rgb_channels"], 255)
            and number(device["fan_ports"], 255),
            "Invalid native capabilities.",
        )
        if key in native:
            spec = native[key]
            # The catalog describes header capacity. A live motherboard
            # configuration reply can expose one additional fixed output.
            onboard = device["accessible"] and key in {
                "0B05:18F3", "0B05:1939", "0B05:19AF", "0B05:1AA6", "0B05:1BED",
            }
            require(
                device["fan_ports"] == spec["pwm"]
                and (device["rgb_channels"] == spec["rgb"]
                     or (onboard and device["rgb_channels"] == spec["rgb"] + 1)),
                "Native capability counts disagree with the catalog.",
            )
    elif backend == "openrgb":
        allowed |= SDK | LINK
        require(key is None or len(key) == 9, "Unexpected OpenRGB identifier.")
        if model is None and key != "0416:C345":
            model = scenarios.get(key, {}).get("model")
        require(label is None or label == model, "Unrecognized SDK model label.")
        require(SDK <= device.keys(), "Incomplete SDK capability fields.")
        require(
            number(device["led_count"], 0xFFFFFFFF)
            and number(device["zone_count"], 4096)
            and number(device["empty_zones"], device["zone_count"])
            and type(device["direct_advertised"]) is bool,
            "Invalid SDK capabilities.",
        )
        if LINK.intersection(device):
            require(
                LINK <= device.keys()
                and number(device["sdk_protocol"], 255)
                and device["mode"] in MODES
                and type(device["native_owned"]) is bool,
                "Invalid SDK link facts.",
            )
    elif backend == "unknown":
        require(key is not None and label == model and version is None, "Invalid manual device.")
    elif key in ("1E71:2007", "1E71:2014"):
        require(
            label == scenarios[key]["model"]
            and device.keys() == BASE
            and type(device["results"]) is dict
            and device["results"].keys() <= {"detection", "rpm", "sensors"},
            "Kraken telemetry reports include only product identity and read-only outcomes.",
        )
    else:
        require(key is None and label is None, "Sensor services cannot include device names.")
    if backend in ("openrgb", "libre_hardware_monitor"):
        require(
            version is None or matches(r"[0-9]{1,3}(?:\.[0-9]{1,3}){1,2}", version),
            "Expected a numeric installed component version.",
        )
    elif backend == "hwmon":
        require(version is None, "Unexpected kernel sensor version.")
    require(device.keys() <= allowed, "Unexpected device field. Remove all personal information.")
    results = device["results"]
    require(
        type(results) is dict
        and results.keys() <= set(FEATURES)
        and all(outcome in OUTCOMES for outcome in results.values()),
        "Unknown function or result.",
    )
    elapsed = device.get("seconds", {})
    require(
        type(elapsed) is dict
        and elapsed.keys() <= {"wake", "reconnect"}
        and all(
            number(value, 86_400) and results.get(event) in OBSERVED
            for event, value in elapsed.items()
        ),
        "Invalid wake or reconnect timing.",
    )


def validate(report, models):
    require(
        type(report) is dict
        and set(report)
        == {"schema", "platform", "os_version", "app_version", "preview", "devices"},
        "Unexpected report fields. Only Airglow hardware reports are accepted.",
    )
    require(report["schema"] == "airglow.hardware-report.v1", "Unsupported report version.")
    require(report["preview"] is False, "Preview and demo data are ineligible.")
    require(report["platform"] in PLATFORMS, "Unknown platform.")
    require(
        report["os_version"] is None
        or matches(r"[0-9]{1,5}(?:\.[0-9]{1,5}){0,2}", report["os_version"]),
        "Unexpected OS version.",
    )
    require(matches(VERSION, report["app_version"]), "Unexpected application version.")
    devices = report["devices"]
    require(type(devices) is list and 1 <= len(devices) <= 256, "Select 1–256 devices.")
    for device in devices:
        check_device(device, report["app_version"], *models)
        require(
            device["backend"] != "hwmon" or report["platform"] == "linux",
            "Kernel hwmon observations require Linux.",
        )
    return report


def admit(path, report, *, owner, build, tested_on, rig, reviewed, consent, models):
    """Store only redacted reports after a person confirms consent and review."""
    require(reviewed is True and consent is True, "Confirm both manual review and owner consent.")
    require(
        number(owner, 2**31 - 1, 1) and number(build, 2**31 - 1, 1),
        "Use positive, locally assigned owner and build numbers.",
    )
    require(date(2000, 1, 1) <= iso_day(tested_on) <= review_day(), "Invalid test day.")
    require(type(rig) is bool, "Invalid rig availability.")
    validate(report, models)
    require(report["app_version"] != "0.0.0", "Synthetic test fixtures cannot enter the archive.")
    # Rediscovery can reorder devices. Retain the number of identical units
    # while making an otherwise unchanged submission idempotent.
    ordered = sorted(report["devices"], key=lambda d: json.dumps(d, sort_keys=True))
    canonical = json.dumps(
        {**report, "devices": ordered}, sort_keys=True, separators=(",", ":"), ensure_ascii=False
    )
    require(len(canonical.encode("utf-8")) <= MAX_BYTES, "Report exceeds storage limit.")
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    with closing(sqlite3.connect(path)) as db, db:
        db.execute("""CREATE TABLE IF NOT EXISTS reports (
            owner INTEGER NOT NULL, build INTEGER NOT NULL, tested_on TEXT NOT NULL,
            rig INTEGER NOT NULL, report TEXT NOT NULL,
            PRIMARY KEY(owner, build, tested_on, report))""")
        db.execute(
            "INSERT OR IGNORE INTO reports VALUES (?,?,?,?,?)",
            (owner, build, tested_on, int(rig), canonical),
        )
        return db.total_changes == 1


def events(path, start, end, models):
    """Read an existing local archive without creating or changing one."""
    if not path.exists():
        return
    require(path.is_file(), "Review database must be a local file.")
    with closing(sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        for owner, build, day, rig, raw in db.execute(
            "SELECT owner, build, tested_on, rig, report FROM reports "
            "WHERE tested_on BETWEEN ? AND ? ORDER BY tested_on, rowid",
            (start.isoformat(), end.isoformat()),
        ):
            require(type(raw) is str and len(raw) <= MAX_BYTES, "Invalid stored report.")
            require(
                number(owner, 2**31 - 1, 1) and number(build, 2**31 - 1, 1) and number(rig, 1),
                "Invalid local review metadata.",
            )
            yield owner, build, iso_day(day), bool(rig), validate(decode(raw), models)
