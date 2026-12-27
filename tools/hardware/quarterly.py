"""Quarterly metrics for the offline hardware pilot. No write path to evidence."""

from __future__ import annotations

import calendar
from collections import Counter, defaultdict
from datetime import date
from statistics import median

from owner_reports import (
    FEATURES,
    HARDWARE,
    OBSERVED,
    OUTCOMES,
    PILOT,
    PLATFORMS,
    iso_day,
    matches,
    read_json,
    require,
    review_day,
    valid_id,
)

# A reported failure remains visible when a later attempt works. Repeated
# submissions cannot turn one reporting owner into several votes.
RANK = ("requested", "works", "partial", "failed")
SCOPE = (
    "platform",
    "hardware_id",
    "model",
    "revision",
    "firmware",
    "connection",
    "usb_interface",
    "os_version",
    "app_version",
    "backend",
    "backend_version",
)
COOLING = ("fan_control", "rpm", "restore")


def quarter_range(quarter, today):
    if not quarter:
        quarter = f"{today.year}-Q{(today.month - 1) // 3 + 1}"
    require(matches(r"20[0-9]{2}-Q[1-4]", quarter), "Expected YYYY-Q1 through YYYY-Q4.")
    year, month = int(quarter[:4]), int(quarter[-1]) * 3
    start = date(year, month - 2, 1)
    require(start <= today, "The selected quarter has not started yet.")
    return start, min(today, date(year, month, calendar.monthrange(year, month)[1]))


def ages(days, end):
    return {
        "newest_days": (end - max(days)).days if days else None,
        "oldest_days": (end - min(days)).days if days else None,
    }


def ratio(count, total):
    return {
        "count": count,
        "sample": total,
        "percent": round(100 * count / total, 1) if total else None,
    }


def registry():
    """The Rust catalog validator owns canonical identity and capability checks.

    Refuse incomplete or unknown records before computing physical totals.
    Older documentation stays in a separate historical bucket.
    """
    data = read_json(HARDWARE / "evidence.json", 16 * 1024 * 1024)
    require(data["schema_version"] == 1, "Unsupported evidence schema.")
    ids = set()
    for test in data["tests"]:
        require(
            test["kind"] in ("historical", "physical") and test["id"] not in ids,
            "Invalid or duplicate evidence record.",
        )
        ids.add(test["id"])
        require(
            test["platform"] in PLATFORMS
            and test["results"].keys() <= set(FEATURES)
            and all(o in OUTCOMES for o in test["results"].values()),
            "Unexpected evidence scope.",
        )
        if test["kind"] == "physical":
            require(
                valid_id(test["hardware_id"])
                and test["source"].startswith("https://")
                and test["connection"] != "unknown"
                and test["steps"]
                and test["os_version"]
                and test["app_version"]
                and test["backend_version"]
                and any(o in OBSERVED for o in test["results"].values()),
                "Incomplete physical evidence record.",
            )
            require(iso_day(test["date"]) <= review_day(), "Future physical test date.")
    return data["tests"]


def pilot_runs(scenarios, tests, mapping=None):
    """Only explicit links to reviewed physical tests advance pilot slots."""
    if mapping is None:
        mapping = read_json(PILOT / "runs.json")
    require(mapping["schema_version"] == 1, "Unexpected run schema.")
    ids = mapping["test_ids"]
    require(type(ids) is list and len(ids) == len(set(ids)), "Duplicate or invalid pilot runs.")
    physical = {t["id"]: t for t in tests if t["kind"] == "physical"}
    grouped = defaultdict(list)
    for ref in ids:
        require(ref in physical, "Pilot runs must link to existing physical tests.")
        test = physical[ref]
        key = test["hardware_id"]
        require(key in scenarios, "Unknown pilot scenario.")
        target = scenarios[key]
        if key == "0416:C345":
            require(
                test["backend"] == "openrgb"
                and test["firmware"]
                and test["usb_interface"] is not None
                and test["model"] != target["model"],
                "Resolve the shared keyboard identity first.",
            )
        else:
            require(test["model"] == target["model"], "Pilot test model mismatch.")
        grouped[(key, test["platform"])].append(test)
    return grouped


def physical_rows(tests, start, end):
    grouped = defaultdict(list)
    historical = undated = 0
    history = []
    for test in tests:
        day = iso_day(test["date"]) if test["date"] else None
        if test["kind"] == "historical":
            historical += 1
            undated += int(day is None)
        elif day and day <= end:
            history.append(day)
            if day >= start:
                grouped[tuple(test.get(k) for k in SCOPE)].append(test)
    scopes = []
    for key, records in sorted(grouped.items(), key=lambda pair: str(pair[0])):
        outcomes = defaultdict(set)
        for test in records:
            for feature, result in test["results"].items():
                if result in OBSERVED:
                    outcomes[feature].add(result)
        # Require a same-test demonstration. Separate passes on different
        # revisions, connections or days cannot establish working cooling.
        fan_pass = any(
            t.get("fan_target") in ("shared", "independent")
            and all(t["results"].get(f) == "works" for f in COOLING)
            for t in records
        )
        scope = dict(zip(SCOPE, key))
        scope.update(
            {
                "tests": [
                    {
                        "id": t["id"],
                        "date": t["date"],
                        "source": t["source"],
                        "fan_target": t.get("fan_target"),
                        "results": t["results"],
                    }
                    for t in records
                ],
                "measured": {k: sorted(v) for k, v in sorted(outcomes.items())},
                "live_lighting": outcomes.get("live_effects") == {"works"},
                "usable_fan_control": fan_pass
                and all(outcomes.get(f) == {"works"} for f in COOLING),
                **ages([iso_day(t["date"]) for t in records], end),
            }
        )
        scopes.append(scope)
    live = [s for s in scopes if "live_effects" in s["measured"]]
    fans = [s for s in scopes if "fan_control" in s["measured"]]
    reconnect = [s["measured"]["reconnect"] for s in scopes if "reconnect" in s["measured"]]
    return {
        "historical_excluded": historical,
        "undated_historical": undated,
        "physical_through_period_end": {"tests": len(history), **ages(history, end)},
        "tests_this_quarter": sum(len(values) for values in grouped.values()),
        "exact_scopes_this_quarter": len(scopes),
        "verified_live_lighting": ratio(sum(s["live_lighting"] for s in live), len(live)),
        "usable_fan_control": ratio(sum(s["usable_fan_control"] for s in fans), len(fans)),
        "reconnect_failures": ratio(sum("failed" in v for v in reconnect), len(reconnect)),
        "reconnect_partial": sum("partial" in v for v in reconnect),
        "scopes": scopes,
    }


def owner_rows(events, end):
    # The build metric uses the owner's local build number. The demand metric
    # independently collapses owners across all of their builds of each OS.
    observations = defaultdict(set)
    builds = defaultdict(lambda: defaultdict(set))
    elapsed = defaultdict(list)
    days = defaultdict(list)
    requests, available = defaultdict(set), defaultdict(set)
    owners, review_days = set(), []
    unresolved_units, unresolved_builds = set(), set()
    for owner, build, day, rig, report in events:
        platform = report["platform"]
        owners.add(owner)
        review_days.append(day)
        units = Counter((d["hardware_id"], d["model"], d["backend"]) for d in report["devices"])
        for device in report["devices"]:
            key = device["hardware_id"]
            for feature, outcome in device["results"].items():
                if outcome not in RANK:
                    continue
                group = (platform, key, device["model"], device["backend"], feature)
                # One anonymous unit's result cannot resolve a request for its
                # twin. No serial or stable per-device key is available here.
                if outcome == "requested" and units[(key, device["model"], device["backend"])] > 1:
                    unresolved_units.add((owner, group))
                    unresolved_builds.add((owner, build, platform))
                observations[(owner, group)].add(outcome)
                days[group].append(day)
                builds[(owner, build, platform)][group].add(outcome)
                if feature in device.get("seconds", {}):
                    elapsed[(owner, group, outcome)].append(device["seconds"][feature])
                if key:
                    requests[(key, platform)].add(owner)
                    if rig:
                        available[(key, platform)].add(owner)

    groups = defaultdict(Counter)
    timings = defaultdict(lambda: defaultdict(list))
    repeated_failures = defaultdict(set)
    for (owner, group), observed in observations.items():
        worst = max(observed, key=RANK.index)
        if worst == "works" and (owner, group) in unresolved_units:
            worst = "requested"
        groups[group][worst] += 1
        # A failed attempt measures a timeout. Keep that separate from the
        # time to recover and count at most one observation per owner.
        if values := elapsed.get((owner, group, worst)):
            timings[group][worst].append(max(values))
        if worst in ("failed", "partial"):
            repeated_failures[(group[1], group[0])].add(owner)

    rows = []
    total = sum(groups.values(), Counter())
    for group, counts in sorted(groups.items(), key=lambda pair: str(pair[0])):
        platform, key, model, backend, feature = group
        row = {
            "platform": platform,
            "hardware_id": key,
            "model": model,
            "backend": backend,
            "feature": feature,
            "owners": sum(counts.values()),
            **{outcome: counts[outcome] for outcome in RANK},
            **ages(days[group], end),
        }
        if group in timings:
            row["timings"] = {
                outcome: {
                    "sample": len(values),
                    "median_seconds": median(values),
                    "longest_seconds": max(values),
                }
                for outcome, values in sorted(timings[group].items())
            }
        rows.append(row)
    reconnect = [row for row in rows if row["feature"] == "reconnect"]
    result = {
        "reviewed_reports": len(review_days),
        "owners": len(owners),
        **ages(review_days, end),
        "unverified_owner_function_requests": sum(total.values()),
        "awaiting_owner_result": total["requested"],
        "negative_or_partial": total["failed"] + total["partial"],
        "all_requested_functions_work": ratio(
            sum(
                ident not in unresolved_builds
                and all(max(statuses, key=RANK.index) == "works" for statuses in by_group.values())
                for ident, by_group in builds.items()
            ),
            len(builds),
        ),
        "reconnect_failures": ratio(
            sum(r["failed"] for r in reconnect),
            sum(r["owners"] - r["requested"] for r in reconnect),
        ),
        "reconnect_partial": sum(r["partial"] for r in reconnect),
        "rows": rows,
    }
    return result, requests, available, repeated_failures


def summarize(events, tests, scenarios, start, end):
    physical = physical_rows(tests, start, end)
    owners, requested, available, problems = owner_rows(events, end)
    families = Counter(
        (scenarios[key]["family"], platform) for key, platform in requested if key in scenarios
    )
    failures = Counter(
        (row["hardware_id"], row["platform"])
        for row in physical["scopes"]
        if any(set(values) & {"failed", "partial"} for values in row["measured"].values())
    )
    priority = []
    for key, target in scenarios.items():
        for platform in PLATFORMS:
            pair = (key, platform)
            priority.append(
                {
                    "hardware_id": key,
                    "platform": platform,
                    "scenario": target["model"],
                    "group": target["group"],
                    "risk": target["risk"],
                    "requesting_owners": len(requested[pair]),
                    "owners_reporting_problems": len(problems[pair]),
                    "physical_problem_scopes": failures[pair],
                    "available_owners": len(available[pair]),
                    "requested_family_ids": families[(target["family"], platform)],
                }
            )
    priority.sort(
        key=lambda r: (
            r["group"] == "Hold",
            -r["requesting_owners"],
            -r["physical_problem_scopes"],
            -r["owners_reporting_problems"],
            -r["available_owners"],
            -r["requested_family_ids"],
            r["group"],
            ("low", "medium", "high").index(r["risk"]),
        )
    )
    outside = [
        {"hardware_id": key, "platform": platform, "requesting_owners": len(codes)}
        for (key, platform), codes in sorted(requested.items())
        if key not in scenarios
    ]
    return {
        "period": {"from": start.isoformat(), "through": end.isoformat()},
        "counting_rules": {
            "physical": "One exact platform, model, ID, revision, connection and software combination. Conflicting results remain visible.",
            "owners": "Unverified. One result per owner, OS, ID, reported model, backend and function. Failures take precedence.",
            "builds": "One owner, build number and OS with at least one request or result. Every included result must work.",
        },
        "physical": physical,
        "owner_reports": owners,
        "pilot_priority": priority,
        "outside_pilot": outside,
    }
